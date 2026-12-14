import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  mkdtempSync,
  mkdirSync,
  readFileSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { Readable } from "node:stream";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { BACKEND, createApi } from "../src/backend.mjs";

import { createSemanticResponse, parseRequest } from "../src/protocol.mjs";
import { analyzeSemanticQueries, createSemanticSession } from "../src/semantic.mjs";
import { readAll } from "../src/cli.mjs";
import { canonicalFileIdentity } from "../src/file-identity.mjs";
import { ANALYSIS_OPERATION, WIRE_PROTOCOL_VERSION } from "../src/generated-protocol.mjs";

const sidecarRoot = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const sidecarPackage = JSON.parse(readFileSync(path.join(sidecarRoot, "package.json"), "utf8"));
const sidecarVersion = sidecarPackage.version;
const executable = process.env.FALLOW_TYPE_AWARE_BIN
  ? path.resolve(process.env.FALLOW_TYPE_AWARE_BIN)
  : path.join(sidecarRoot, "fallow-type-aware.mjs");

const makeProject = () => mkdtempSync(path.join(tmpdir(), "fallow-type-aware-"));

test("status reports protocol and backend without a project request", () => {
  const result = spawnSync(executable, ["--status"], { encoding: "utf8" });
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(JSON.parse(result.stdout), {
    package_version: sidecarVersion,
    protocol_version: WIRE_PROTOCOL_VERSION,
    backend_family: BACKEND.family,
    backend_version: BACKEND.version,
  });
});

const write = (root, relativePath, contents) => {
  const fileName = path.join(root, relativePath);
  mkdirSync(path.dirname(fileName), { recursive: true });
  writeFileSync(fileName, contents);
};

const semanticRequest = (root, queries, options = {}) => ({
  protocol_version: WIRE_PROTOCOL_VERSION,
  operation: ANALYSIS_OPERATION,
  root,
  projects: options.projects ?? ["tsconfig.json"],
  evidence_limit: options.evidenceLimit ?? 40,
  queries,
});

test("unexpected semantic backend failures propagate instead of becoming abstentions", () => {
  const root = makeProject();
  const backendError = new Error("injected backend failure");
  let closed = false;
  try {
    const parsed = parseRequest(
      semanticRequest(root, [
        {
          id: 0,
          operation: "api-surface",
          entry_points: [],
          private_leak_candidates: [],
        },
      ]),
    );
    assert.throws(
      () =>
        analyzeSemanticQueries(parsed, {
          createApi: () => ({
            updateSnapshot: () => {
              throw backendError;
            },
            close: () => {
              closed = true;
            },
          }),
        }),
      backendError,
    );
    assert.equal(closed, true);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 validates request-scoped private leak candidates", () => {
  const root = makeProject();
  try {
    const base = {
      id: 0,
      operation: "api-surface",
      entry_points: [],
      private_leak_candidates: [
        {
          id: 4,
          path: "src/api.ts",
          export_name: "run",
          type_name: "PrivateOptions",
        },
      ],
    };
    assert.equal(
      parseRequest(semanticRequest(root, [base])).queries[0].privateLeakCandidates[0].id,
      4,
    );
    assert.throws(
      () =>
        parseRequest(
          semanticRequest(root, [
            {
              ...base,
              private_leak_candidates: [
                ...base.private_leak_candidates,
                { ...base.private_leak_candidates[0] },
              ],
            },
          ]),
        ),
      /duplicate candidate id 4/,
    );
    assert.throws(
      () =>
        parseRequest(
          semanticRequest(root, [
            {
              ...base,
              private_leak_candidates: [
                { ...base.private_leak_candidates[0], path: path.resolve(root, "src/api.ts") },
              ],
            },
          ]),
        ),
      /must be project-relative/,
    );
    assert.throws(
      () =>
        parseRequest(
          semanticRequest(root, [
            {
              ...base,
              private_leak_candidates: [{ ...base.private_leak_candidates[0], unexpected: true }],
            },
          ]),
        ),
      /unknown field unexpected/,
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

const symbolIdentity = ({
  source,
  marker,
  file,
  namespace,
  declarationKind,
  exportedName,
  localName = exportedName,
  owner,
}) => ({
  path: file,
  namespace,
  declaration_kind: declarationKind,
  exported_name: exportedName,
  local_name: localName,
  ...utf8Position(source, marker),
  ...(owner === undefined ? {} : { owner }),
});

const classMemberQuery = ({
  id,
  file,
  owner,
  member,
  kind = "class_method",
  line = 2,
  col = 2,
}) => ({
  id,
  operation: "symbol-use",
  symbol: {
    path: file,
    namespace: "value",
    declaration_kind: kind,
    exported_name: member,
    local_name: member,
    owner,
    line,
    col,
  },
  framework_contracts: [],
});

const utf8Position = (source, marker, occurrence = 1) => {
  let markerOffset = -1;
  for (let found = 0; found < occurrence; found += 1) {
    markerOffset = source.indexOf(marker, markerOffset + 1);
    assert.notEqual(markerOffset, -1, `marker ${marker} occurrence ${occurrence} exists`);
  }
  const lineStart = source.lastIndexOf("\n", markerOffset - 1) + 1;
  return {
    line: source.slice(0, markerOffset).split("\n").length,
    col: Buffer.byteLength(source.slice(lineStart, markerOffset), "utf8"),
  };
};

const runSidecar = (body) => {
  const stdout = execFileSync(executable, {
    cwd: sidecarRoot,
    input: JSON.stringify(body),
    encoding: "utf8",
  });
  return JSON.parse(stdout);
};

test("uses physical file identity across alternate spellings and symlinks", () => {
  const root = makeProject();
  try {
    write(root, "src/Service.ts", "export class Service {}\n");
    symlinkSync(path.join("src", "Service.ts"), path.join(root, "service-link.ts"));

    const direct = path.join(root, "src", "Service.ts");
    const alternate = path.join(root, "src", "..", "src", ".", "Service.ts");
    const symlink = path.join(root, "service-link.ts");

    assert.equal(canonicalFileIdentity(alternate), canonicalFileIdentity(direct));
    assert.equal(canonicalFileIdentity(symlink), canonicalFileIdentity(direct));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("keeps case-different physical files distinct when the filesystem supports them", (t) => {
  const root = makeProject();
  try {
    write(root, "src/Service.ts", "export class UpperService {}\n");
    write(root, "src/service.ts", "export class LowerService {}\n");

    const upper = path.join(root, "src", "Service.ts");
    const lower = path.join(root, "src", "service.ts");
    const upperStat = statSync(upper);
    const lowerStat = statSync(lower);
    if (upperStat.dev === lowerStat.dev && upperStat.ino === lowerStat.ino) {
      t.skip("filesystem is case-insensitive");
      return;
    }

    assert.notEqual(canonicalFileIdentity(upper), canonicalFileIdentity(lower));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("keeps unresolved case-different paths distinct", () => {
  const root = makeProject();
  try {
    const upper = path.join(root, "Missing.ts");
    const lower = path.join(root, "missing.ts");

    assert.notEqual(canonicalFileIdentity(upper), canonicalFileIdentity(lower));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("confirms a nested generic class-member use", () => {
  const root = makeProject();
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src"] }),
    );
    write(
      root,
      "src/client.ts",
      `export class GenericClient<T> {
  used(value: T): void {}
  dead(value: T): void {}
  usedProperty!: T;
  deadProperty!: T;
}
`,
    );
    write(
      root,
      "src/service.ts",
      `import { GenericClient } from "./client.js";
class BaseService<TClient> {
  constructor(protected readonly client: TClient) {}
}
export class StringService extends BaseService<GenericClient<string>> {
  run(): void {
    this.client.used("ok");
    console.log(this.client.usedProperty);
  }
}
`,
    );

    const response = runSidecar(
      semanticRequest(root, [
        classMemberQuery({
          id: 0,
          file: "src/client.ts",
          owner: "GenericClient",
          member: "used",
        }),
        classMemberQuery({
          id: 1,
          file: "src/client.ts",
          owner: "GenericClient",
          member: "dead",
          line: 3,
        }),
        classMemberQuery({
          id: 2,
          file: "src/client.ts",
          owner: "GenericClient",
          member: "usedProperty",
          kind: "class_property",
          line: 4,
        }),
        classMemberQuery({
          id: 3,
          file: "src/client.ts",
          owner: "GenericClient",
          member: "deadProperty",
          kind: "class_property",
          line: 5,
        }),
      ]),
    );

    assert.deepEqual(
      response.results
        .filter((result) => result.assertion === "confirmed-used")
        .map((result) => result.query_id),
      [0, 2],
    );
    assert.deepEqual(
      response.results
        .filter((result) => result.assertion !== "confirmed-used")
        .map((result) => result.query_id),
      [1, 3],
    );
    assert.deepEqual(response.selected_tsconfigs, ["tsconfig.json"]);
    assert.deepEqual(
      response.results.map((result) => result.projects),
      [["tsconfig.json"], ["tsconfig.json"], ["tsconfig.json"], ["tsconfig.json"]],
    );
    assert.equal("candidate_count" in response.projects[0], false);
    assert.equal("confirmed_used_count" in response.projects[0], false);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("confirms a generic class member through mapped type and indexed access", () => {
  const root = makeProject();
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src"] }),
    );
    write(
      root,
      "src/client.ts",
      `export class Client {
  execute(): void {}
}
type ClientView<T> = { [K in keyof T]: T[K] };
const view: ClientView<Client> = new Client();
view["execute"]();
`,
    );

    const response = runSidecar(
      semanticRequest(root, [
        classMemberQuery({
          id: 0,
          file: "src/client.ts",
          owner: "Client",
          member: "execute",
        }),
      ]),
    );

    assert.equal(response.results[0].assertion, "confirmed-used");
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

const DEFAULT_EXPORTED_RENDERERS = [
  ["a default class declaration", "export default class Renderer {\n  update(_n: number) {}\n}\n"],
  [
    "an export assignment of a class",
    "class Renderer {\n  update(_n: number) {}\n}\nexport default Renderer;\n",
  ],
  [
    "a default export specifier",
    "class Renderer {\n  update(_n: number) {}\n}\nexport { Renderer as default };\n",
  ],
  ["an anonymous default class", "export default class {\n  update(_n: number) {}\n}\n"],
];

const writeRefConsumer = (root) => {
  write(
    root,
    "src/react.ts",
    `export const useRef = <T>(value: T | null): { current: T | null } => ({ current: value });
export const useEffect = (effect: () => void, _deps: unknown[]): void => effect();
`,
  );
  write(
    root,
    "src/index.ts",
    `import Renderer from "./renderer";
import { useEffect, useRef } from "./react";
export const plot = (n: number): void => {
  const renderer = useRef<Renderer>(null);
  useEffect(() => {
    renderer.current = new Renderer();
  }, []);
  useEffect(() => {
    renderer.current?.update(n);
  }, [n]);
};
`,
  );
};

for (const [form, rendererSource] of DEFAULT_EXPORTED_RENDERERS) {
  test(`confirms a member of ${form} that the syntactic owner names default`, () => {
    const root = makeProject();
    try {
      write(
        root,
        "tsconfig.json",
        JSON.stringify({ compilerOptions: { strict: true }, include: ["src"] }),
      );
      write(root, "src/renderer.ts", rendererSource);
      writeRefConsumer(root);

      const response = runSidecar(
        semanticRequest(root, [
          classMemberQuery({
            id: 0,
            file: "src/renderer.ts",
            owner: "default",
            member: "update",
            ...utf8Position(rendererSource, "update("),
          }),
        ]),
      );

      assert.equal(response.results[0].assertion, "confirmed-used");
      assert.equal(response.results[0].data.symbol.owner, "default");
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
}

const NOT_DEFAULT_CLASS_MEMBERS = [
  ["a default interface", "export default interface Shape {\n  m(): void;\n}\n"],
  [
    "an interface that merges with the default class",
    "class Shape {}\ninterface Shape {\n  m(): void;\n}\nexport default Shape;\n",
  ],
  [
    "a type-only default specifier",
    "class Shape {\n  m() {}\n}\nexport type { Shape as default };\n",
  ],
  ["an export assignment with equals", "class Shape {\n  m() {}\n}\nexport = Shape;\n"],
  [
    "a default export of an ambient module",
    'declare module "shapes" {\n  class Shape {\n    m(): void;\n  }\n  export default Shape;\n}\n',
  ],
];

for (const [form, source] of NOT_DEFAULT_CLASS_MEMBERS) {
  test(`does not resolve the default owner for ${form}`, () => {
    const root = makeProject();
    try {
      write(
        root,
        "tsconfig.json",
        JSON.stringify({ compilerOptions: { strict: true }, include: ["src"] }),
      );
      write(root, "src/shape.ts", source);

      const response = runSidecar(
        semanticRequest(root, [
          classMemberQuery({
            id: 0,
            file: "src/shape.ts",
            owner: "default",
            member: "m",
            ...utf8Position(source, "m("),
          }),
        ]),
      );

      const [result] = response.results;
      assert.notEqual(result.assertion, "confirmed-used");
      assert.notEqual(result.assertion, "confirmed-no-static-references");
      assert.notEqual(result.reason_code, null);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
}

test("does not give the default owner to a class that is not the default export", () => {
  const root = makeProject();
  try {
    const source = `export class Renderer {
  update(_n: number) {}
}
class Other {}
export default Other;
const make = () => {
  class Nested {
    update(_n: number) {}
  }
  return new Nested();
};
make().update(1);
new Renderer().update(1);
`;
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src"] }),
    );
    write(root, "src/renderer.ts", source);

    const response = runSidecar(
      semanticRequest(root, [
        classMemberQuery({
          id: 0,
          file: "src/renderer.ts",
          owner: "default",
          member: "update",
          ...utf8Position(source, "update("),
        }),
        classMemberQuery({
          id: 1,
          file: "src/renderer.ts",
          owner: "default",
          member: "update",
          ...utf8Position(source, "update(", 2),
        }),
      ]),
    );

    for (const result of response.results) {
      assert.notEqual(result.assertion, "confirmed-used");
      assert.equal(result.reason_code, "unknown-symbol");
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("retains Angular template-only members without claiming a checker use", () => {
  const root = makeProject();
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({
        compilerOptions: { experimentalDecorators: true, strict: true },
        include: ["src"],
      }),
    );
    const source = `declare const Component: ClassDecorator;
@Component
export class GreetingComponent {
  label = "hello";
}
export const template = "{{ label }}";
`;
    write(root, "src/component.ts", source);
    const declaration = utf8Position(source, 'label = "hello"');

    const response = runSidecar(
      semanticRequest(root, [
        classMemberQuery({
          id: 0,
          file: "src/component.ts",
          owner: "GreetingComponent",
          member: "label",
          kind: "class_property",
          ...declaration,
        }),
      ]),
    );

    assert.notEqual(response.results[0].assertion, "confirmed-used");
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

for (const [testName, extension, template] of [
  [
    "retains Vue template-only members without claiming a checker use",
    "vue",
    "<template>{{ model.title }}</template>\n",
  ],
  [
    "retains Astro template-only members without claiming a checker use",
    "astro",
    "<h1>{model.title}</h1>\n",
  ],
]) {
  test(testName, () => {
    const root = makeProject();
    try {
      write(
        root,
        "tsconfig.json",
        JSON.stringify({ compilerOptions: { strict: true }, include: ["src"] }),
      );
      const source = `export class ViewModel {
  title = "hello";
}
`;
      write(root, "src/model.ts", source);
      write(root, `src/component.${extension}`, template);
      const declaration = utf8Position(source, 'title = "hello"');

      const response = runSidecar(
        semanticRequest(root, [
          classMemberQuery({
            id: 0,
            file: "src/model.ts",
            owner: "ViewModel",
            member: "title",
            kind: "class_property",
            ...declaration,
          }),
        ]),
      );

      assert.notEqual(response.results[0].assertion, "confirmed-used");
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
}

test("finds a class member used only from an explicitly opened consumer project", () => {
  const root = makeProject();
  try {
    write(
      root,
      "packages/lib/tsconfig.json",
      JSON.stringify({
        compilerOptions: { composite: true, strict: true },
        include: ["src"],
      }),
    );
    write(
      root,
      "packages/lib/src/client.ts",
      `export class Client {
  execute(): void {}
}
`,
    );
    write(
      root,
      "packages/app/tsconfig.json",
      JSON.stringify({
        compilerOptions: { strict: true },
        include: ["src"],
        references: [{ path: "../lib" }],
      }),
    );
    write(
      root,
      "packages/app/src/main.ts",
      `import { Client } from "../../lib/src/client.js";
new Client().execute();
`,
    );

    const response = runSidecar(
      semanticRequest(
        root,
        [
          classMemberQuery({
            id: 0,
            file: "packages/lib/src/client.ts",
            owner: "Client",
            member: "execute",
          }),
        ],
        { projects: ["packages/lib/tsconfig.json", "packages/app/tsconfig.json"] },
      ),
    );

    assert.equal(response.results[0].assertion, "confirmed-used");
    assert.deepEqual(response.selected_tsconfigs, [
      "packages/app/tsconfig.json",
      "packages/lib/tsconfig.json",
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 batches exact export and type-use queries through one Program", () => {
  const root = makeProject();
  try {
    const apiSource = [
      "export interface User { id: string }",
      "export const make = (user: User): User => user;",
      "",
    ].join("\n");
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/api.ts", apiSource);
    write(
      root,
      "src/consumer.ts",
      [
        'import { make, type User } from "./api";',
        'const user: User = { id: "1" };',
        "export const result = make(user);",
        "",
      ].join("\n"),
    );

    const user = symbolIdentity({
      source: apiSource,
      marker: "User",
      file: "src/api.ts",
      namespace: "type",
      declarationKind: "interface",
      exportedName: "User",
    });
    const make = symbolIdentity({
      source: apiSource,
      marker: "make",
      file: "src/api.ts",
      namespace: "value",
      declarationKind: "variable",
      exportedName: "make",
    });
    const response = runSidecar(
      semanticRequest(root, [
        { id: 0, operation: "symbol-use", symbol: user },
        { id: 1, operation: "symbol-use", symbol: make },
        { id: 2, operation: "symbol-trace", symbol: make },
      ]),
    );

    assert.equal(response.protocol_version, WIRE_PROTOCOL_VERSION);
    assert.equal(response.operation, "semantic-queries");
    assert.equal(response.projects.length, 1);
    assert.equal(response.projects[0].program_reused, true);
    assert.equal(Object.hasOwn(response, "diagnostics"), false);
    assert.ok(
      response.results.every(
        (result) =>
          !Object.hasOwn(result, "diagnostics") && !Object.hasOwn(result, "compiler_diagnostics"),
      ),
    );
    assert.deepEqual(
      response.results.map((result) => result.assertion),
      ["confirmed-used", "confirmed-used", "references-found"],
    );
    const userPaths = response.results[0].evidence.map((entry) => entry.path);
    assert.equal(new Set(userPaths).size, userPaths.length);
    assert.ok(response.results[0].total_evidence_count >= response.results[0].evidence.length);
    assert.equal(response.results[0].data.symbol.namespace, "type");
    assert.ok(response.results[2].evidence.some((entry) => entry.role === "declaration"));
    assert.ok(response.results[2].evidence.some((entry) => entry.source === "checker"));
    const directAnalysis = analyzeSemanticQueries(
      parseRequest(
        semanticRequest(root, [
          { id: 0, operation: "symbol-use", symbol: user },
          { id: 1, operation: "symbol-use", symbol: make },
        ]),
      ),
    );
    assert.equal(directAnalysis.sourceScanCount, 2);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 applies ts-ignore directives to binding diagnostics", () => {
  const root = makeProject();
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    const source = `export class Service {
  run(): void {}
}
`;
    write(root, "src/service.ts", source);
    write(root, "src/consumer.ts", 'import { Service } from "./service";\nnew Service().run();\n');
    const declarations = (directive) => `declare namespace Runtime {
\t/** @deprecated */
${directive}\texport const arguments: never;
}
`;
    const query = {
      id: 0,
      operation: "symbol-use",
      symbol: symbolIdentity({
        source,
        marker: "run()",
        file: "src/service.ts",
        namespace: "value",
        declarationKind: "class_method",
        exportedName: "run",
        owner: "Service",
      }),
    };
    const assertion = (directive) => {
      write(root, "src/ambient.d.ts", declarations(directive));
      const [result] = runSidecar(semanticRequest(root, [query])).results;
      return [result.assertion, result.reason_code ?? null];
    };

    assert.deepEqual(assertion("\t// @ts-ignore\n"), ["confirmed-used", null]);
    assert.deepEqual(assertion("\t// @ts-expect-error\n\n"), ["confirmed-used", null]);
    const blocked = ["no-confirmed-use", "blocking-diagnostics"];
    assert.deepEqual(assertion(""), blocked);
    assert.deepEqual(assertion("\t// @ts-ignore\n\t/** @deprecated */\n"), blocked);
    write(
      root,
      "src/ambient.d.ts",
      "// @ts-ignore\ndeclare const twice: number;\n// @ts-ignore\ndeclare const twice: number;\n",
    );
    const [duplicate] = runSidecar(semanticRequest(root, [query])).results;
    assert.deepEqual([duplicate.assertion, duplicate.reason_code], blocked);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 does not treat paired accessors as uses of each other", () => {
  const root = makeProject();
  try {
    const source = `export class Accessor {
  get value(): string { return ""; }
  set value(next: string) { console.log(next); }
}
`;
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/accessor.ts", source);
    const identities = ["get value", "set value"].map((marker) =>
      symbolIdentity({
        source,
        marker,
        file: "src/accessor.ts",
        namespace: "value",
        declarationKind: "class_method",
        exportedName: "value",
        owner: "Accessor",
      }),
    );

    const response = runSidecar(
      semanticRequest(
        root,
        identities.map((symbol, id) => ({ id, operation: "symbol-use", symbol })),
      ),
    );

    assert.deepEqual(
      response.results.map(({ assertion }) => assertion),
      ["no-confirmed-use", "no-confirmed-use"],
    );
    assert.ok(response.results.every(({ reason_code }) => reason_code === "accessor-pair"));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 credits a read to the getter and a write to the setter of an accessor pair", () => {
  const root = makeProject();
  try {
    const pair = (name) => `export class ${name} {
  get value(): string { return ""; }
  set value(next: string) { console.log(next); }
}
`;
    const owners = ["Read", "Written", "Compound", "Shorthand", "Looped", "Incremented"];
    const source = owners.map(pair).join("");
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/accessor.ts", source);
    write(
      root,
      "src/consumer.ts",
      `import { Compound, Incremented, Looped, Read, Shorthand, Written } from "./accessor";
console.log(new Read().value);
new Written().value = "next";
const compound = new Compound();
compound.value += "next";
let value = "";
({ value } = new Shorthand());
console.log(value);
const looped = new Looped();
for (looped.value of ["a", "b"]) console.log("loop");
const incremented = new Incremented();
incremented.value++;
`,
    );
    const queries = owners.flatMap((owner, index) =>
      ["get value", "set value"].map((marker) => ({
        operation: "symbol-use",
        symbol: {
          ...symbolIdentity({
            source,
            marker,
            file: "src/accessor.ts",
            namespace: "value",
            declarationKind: "class_method",
            exportedName: "value",
            owner,
          }),
          ...utf8Position(source, marker, index + 1),
        },
      })),
    );

    const response = runSidecar(
      semanticRequest(
        root,
        queries.map((query, id) => ({ id, ...query })),
      ),
    );

    assert.deepEqual(
      response.results.map(({ assertion }) => assertion),
      [
        "confirmed-used",
        "no-confirmed-use",
        "no-confirmed-use",
        "confirmed-used",
        "confirmed-used",
        "confirmed-used",
        "confirmed-used",
        "no-confirmed-use",
        "no-confirmed-use",
        "confirmed-used",
        "confirmed-used",
        "confirmed-used",
      ],
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

const discoveredEntryNames = (root, exportsField, files) => {
  write(
    root,
    "tsconfig.json",
    JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
  );
  write(root, "package.json", JSON.stringify({ exports: exportsField }));
  for (const [file, name] of Object.entries(files)) {
    write(root, file, `export interface ${name} { value: string }\n`);
  }
  const request = semanticRequest(root, [
    { id: 0, operation: "api-surface", entry_points: [], private_leak_candidates: [] },
  ]);
  return analyzeSemanticQueries(parseRequest(request))
    .results[0].data.entries.map((entry) => entry.exposed.exported_name)
    .toSorted();
};

test("package wildcard entries let one capture span directories, as Node does", () => {
  const root = makeProject();
  try {
    assert.deepEqual(
      discoveredEntryNames(
        root,
        { "./*": "./src/*.ts" },
        { "src/top.ts": "Top", "src/nested/deep.ts": "Deep" },
      ),
      ["Deep", "Top"],
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("package wildcard entries accept a digit right after a repeated star", () => {
  const root = makeProject();
  try {
    assert.deepEqual(
      discoveredEntryNames(
        root,
        { "./*": "./src/*/*2x.ts" },
        { "src/icon/icon2x.ts": "Icon", "src/icon/other2x.ts": "Other" },
      ),
      ["Icon"],
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("package wildcard entries keep a root output target to one segment", () => {
  const root = makeProject();
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["**/*.ts"] }),
    );
    write(root, "package.json", JSON.stringify({ exports: { "./*": "./part-*.js" } }));
    write(root, "part-top.ts", "export interface Top { value: string }\n");
    write(root, "part-nested/deep.ts", "export interface Deep { value: string }\n");
    const request = semanticRequest(root, [
      { id: 0, operation: "api-surface", entry_points: [], private_leak_candidates: [] },
    ]);
    const names = analyzeSemanticQueries(parseRequest(request))
      .results[0].data.entries.map((entry) => entry.exposed.exported_name)
      .toSorted();
    assert.deepEqual(names, ["Top"]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("package wildcard entries give every star of a target the same capture", () => {
  const root = makeProject();
  try {
    assert.deepEqual(
      discoveredEntryNames(
        root,
        { "./*": "./src/*/*.ts" },
        { "src/alpha/alpha.ts": "Same", "src/alpha/beta.ts": "Mismatched" },
      ),
      ["Same"],
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 maps public API leaks and project-local public-signature coupling", () => {
  const root = makeProject();
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "package.json", JSON.stringify({ exports: { ".": "./src/index.ts" } }));
    write(root, "src/model.ts", "export interface ModelType { id: string }\n");
    write(
      root,
      "src/api.ts",
      [
        'import type { ModelType } from "./model";',
        "interface Hidden { token: string }",
        "export interface PublicResult { hidden: Hidden; model: ModelType }",
        "export interface SecondResult { model: ModelType }",
        "",
      ].join("\n"),
    );
    write(root, "src/index.ts", 'export type { PublicResult, SecondResult } from "./api";\n');

    const apiRequest = semanticRequest(root, [
      {
        id: 10,
        operation: "api-surface",
        entry_points: ["src/index.ts"],
        private_leak_candidates: [
          {
            id: 7,
            path: "src/api.ts",
            export_name: "PublicResult",
            type_name: "Hidden",
          },
        ],
      },
      {
        id: 11,
        operation: "type-coupling",
        entry_points: ["src/index.ts"],
        include_cycles: true,
      },
    ]);
    const response = runSidecar(apiRequest);
    const directAnalysis = analyzeSemanticQueries(parseRequest(apiRequest));
    assert.equal(directAnalysis.sourceScanCount, 0);

    const api = response.results[0];
    assert.equal(api.assertion, "leak-confirmed");
    assert.equal(api.status, "complete");
    assert.ok(
      api.data.leaks.some(
        (leak) =>
          leak.exposed_symbol.exported_name === "PublicResult" &&
          leak.private_declaration.local_name === "Hidden",
      ),
    );
    assert.deepEqual(api.data.private_leak_confirmation, {
      requested_candidate_count: 1,
      confirmation_complete: true,
      confirmed_candidate_ids: [7],
    });
    assert.match(api.data.entries[0].signature_fingerprint, /^sha256:[0-9a-f]{64}$/u);
    assert.ok(
      api.data.entries[0].referenced_types.some(
        (reference) => reference.declaration.local_name === "Hidden",
      ),
    );
    const coupling = response.results[1];
    assert.equal(coupling.assertion, "coupling-found");
    assert.equal(coupling.data.scope, "project-local-public-signatures");
    assert.equal(coupling.data.direction, "directed");
    assert.equal(coupling.data.project_size, 3);
    assert.equal(coupling.data.distinct_coupled_files, 2);
    assert.equal(coupling.data.edge_count, 2);
    assert.equal(coupling.data.coupled_file_percentage, (2 / 3) * 100);
    assert.equal(coupling.data.p50_distinct_connections, 1);
    assert.equal(coupling.data.p90_distinct_connections, 1);
    assert.equal(coupling.data.concentration, 1);
    assert.ok(
      coupling.data.files.some(
        (entry) => entry.path === "src/api.ts" && entry.outgoing_files.includes("src/model.ts"),
      ),
    );
    assert.equal(coupling.data.top_contributors[0].path, "src/api.ts");
    assert.deepEqual(coupling.data.cycles, []);
    assert.equal(coupling.data.files[0].outgoing_label, "public API depends on");
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 resolves checker-inferred public return types", () => {
  const root = makeProject();
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/model.ts", "export class ExternalModel { id = 'ok' }\n");
    write(
      root,
      "src/index.ts",
      [
        'import { ExternalModel } from "./model";',
        "class Hidden { token = 'secret' }",
        "export const create = () => new Hidden();",
        "export const createModel = () => new ExternalModel();",
        "",
      ].join("\n"),
    );

    const response = runSidecar(
      semanticRequest(root, [
        {
          id: 12,
          operation: "api-surface",
          entry_points: ["src/index.ts"],
          private_leak_candidates: [],
        },
        {
          id: 13,
          operation: "type-coupling",
          entry_points: ["src/index.ts"],
          include_cycles: false,
        },
      ]),
    );
    const api = response.results[0];
    assert.equal(api.status, "complete");
    assert.ok(
      api.data.entries
        .find((entry) => entry.exposed.exported_name === "create")
        .referenced_types.some((reference) => reference.declaration.local_name === "Hidden"),
    );
    assert.ok(
      api.data.entries
        .find((entry) => entry.exposed.exported_name === "createModel")
        .referenced_types.some((reference) => reference.declaration.local_name === "ExternalModel"),
    );
    assert.ok(
      api.data.leaks.some(
        (leak) =>
          leak.exposed_symbol.exported_name === "create" &&
          leak.private_declaration.local_name === "Hidden",
      ),
    );
    assert.ok(
      !api.data.leaks.some((leak) => leak.private_declaration.local_name === "ExternalModel"),
    );
    const coupling = response.results[1];
    assert.ok(
      coupling.data.files.some(
        (entry) => entry.path === "src/index.ts" && entry.outgoing_files.includes("src/model.ts"),
      ),
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("api-surface reads type arguments only from type references and keeps stderr clean", () => {
  const root = makeProject();
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    const plain = Array.from(
      { length: 8 },
      (_, index) =>
        `interface Options${index} { value: string }\n` +
        `export function run${index}(options: Options${index}): string { return options.value; }\n`,
    );
    write(
      root,
      "src/model.ts",
      [
        "interface Item { id: string }",
        "export interface Box<T> { value: T }",
        'export const makeBox = (): Box<Item> => ({ value: { id: "a" } });',
        "",
      ].join("\n"),
    );
    write(
      root,
      "src/index.ts",
      [...plain, 'import { makeBox } from "./model";', "export const boxed = makeBox();", ""].join(
        "\n",
      ),
    );

    const result = spawnSync(executable, {
      cwd: sidecarRoot,
      input: JSON.stringify(
        semanticRequest(root, [
          {
            id: 125,
            operation: "api-surface",
            entry_points: ["src/index.ts"],
            private_leak_candidates: [],
          },
        ]),
      ),
      encoding: "utf8",
    });

    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stderr, "");
    const api = JSON.parse(result.stdout).results[0];
    assert.equal(api.status, "complete");
    const referenced = (name) =>
      api.data.entries
        .find((entry) => entry.exposed.exported_name === name)
        .referenced_types.map((reference) => reference.declaration.local_name);
    assert.deepEqual(referenced("run0"), ["Options0"]);
    assert.deepEqual(referenced("boxed").toSorted(), ["Box", "Item"]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 resolves checker-inferred generic constraints", () => {
  const root = makeProject();
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(
      root,
      "src/model.ts",
      [
        "export interface LocalConstraint { token: string }",
        "export const genericIdentity = <T extends LocalConstraint>(value: T) => value;",
        "",
      ].join("\n"),
    );
    write(
      root,
      "src/index.ts",
      'import { genericIdentity } from "./model";\nexport const inferredIdentity = genericIdentity;\n',
    );

    const response = runSidecar(
      semanticRequest(root, [
        {
          id: 120,
          operation: "api-surface",
          entry_points: ["src/index.ts"],
          private_leak_candidates: [],
        },
        {
          id: 121,
          operation: "type-coupling",
          entry_points: ["src/index.ts"],
          include_cycles: false,
        },
      ]),
    );

    const api = response.results[0];
    assert.deepEqual(
      api.data.entries[0].referenced_types.map((reference) => reference.declaration.local_name),
      ["LocalConstraint"],
    );
    const coupling = response.results[1];
    assert.deepEqual(
      coupling.data.edges.map((edge) => [edge.source.path, edge.target.path]),
      [["src/index.ts", "src/model.ts"]],
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 propagates unresolved Svelte virtual-module exports", () => {
  const root = makeProject();
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({
        compilerOptions: {
          allowArbitraryExtensions: true,
          module: "ESNext",
          moduleResolution: "Bundler",
          strict: true,
        },
        include: ["src/**/*.ts"],
      }),
    );
    write(
      root,
      "src/svelte.d.ts",
      'declare module "*.svelte" { const component: unknown; export default component; }\n',
    );
    write(
      root,
      "src/button.svelte",
      '<script lang="ts" module>export const buttonVariants = "";</script>\n',
    );
    const source = [
      'export { buttonVariants } from "./button.svelte";',
      "export const local = 1;",
      "",
    ].join("\n");
    write(root, "src/index.ts", source);

    const response = runSidecar(
      semanticRequest(root, [
        { id: 122, operation: "api-surface", entry_points: ["src/index.ts"] },
        {
          id: 123,
          operation: "type-coupling",
          entry_points: ["src/index.ts"],
          include_cycles: false,
        },
        {
          id: 124,
          operation: "symbol-use",
          symbol: symbolIdentity({
            source,
            marker: "local",
            file: "src/index.ts",
            namespace: "value",
            declarationKind: "export",
            exportedName: "local",
          }),
        },
      ]),
    );

    for (const result of response.results) {
      assert.equal(result.status, "unavailable");
      assert.equal(result.reason_code, "svelte-virtual-module-exports");
      assert.deepEqual(result.omissions, [
        { reason_code: "svelte-virtual-module-exports", count: 1 },
      ]);
      assert.match(result.actions[0], /svelte-check/);
    }
    assert.equal(response.projects[0].status, "unavailable");
    assert.equal(response.projects[0].reason_code, "svelte-virtual-module-exports");
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 reports public-signature cycles spanning three files", () => {
  const root = makeProject();
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/a.ts", 'import type { B } from "./b";\nexport interface A { b: B }\n');
    write(root, "src/b.ts", 'import type { C } from "./c";\nexport interface B { c: C }\n');
    write(root, "src/c.ts", 'import type { A } from "./a";\nexport interface C { a: A }\n');
    write(
      root,
      "src/index.ts",
      [
        'export type { A } from "./a";',
        'export type { B } from "./b";',
        'export type { C } from "./c";',
        "",
      ].join("\n"),
    );

    const response = runSidecar(
      semanticRequest(root, [
        {
          id: 13,
          operation: "type-coupling",
          entry_points: ["src/index.ts"],
          include_cycles: true,
        },
      ]),
    );
    const coupling = response.results[0];
    assert.equal(coupling.status, "complete");
    assert.deepEqual(coupling.data.cycles, [["src/a.ts", "src/b.ts", "src/c.ts", "src/a.ts"]]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 confirms a requested private leak beyond bounded evidence", () => {
  const root = makeProject();
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    const declarations = Array.from({ length: 45 }, (_, index) => {
      const suffix = String(index).padStart(2, "0");
      return [
        `interface Hidden${suffix} { value: string }`,
        `export interface Public${suffix} { hidden: Hidden${suffix} }`,
      ].join("\n");
    }).join("\n");
    write(root, "src/index.ts", `${declarations}\n`);

    const response = runSidecar(
      semanticRequest(
        root,
        [
          {
            id: 20,
            operation: "api-surface",
            entry_points: ["src/index.ts"],
            private_leak_candidates: [
              {
                id: 900,
                path: "src/index.ts",
                export_name: "Public44",
                type_name: "Hidden44",
              },
            ],
          },
        ],
        { evidenceLimit: 1 },
      ),
    );
    const api = response.results[0];
    assert.equal(api.data.total_leak_count, 45);
    assert.equal(api.data.leaks.length, 1);
    assert.deepEqual(api.data.private_leak_confirmation, {
      requested_candidate_count: 1,
      confirmation_complete: true,
      confirmed_candidate_ids: [900],
    });
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 reports every missing requested entry point", () => {
  const root = makeProject();
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/index.ts", "export interface PublicResult { value: string }\n");

    const response = runSidecar(
      semanticRequest(root, [
        {
          id: 12,
          operation: "api-surface",
          entry_points: ["src/index.ts", "src/missing.ts"],
          private_leak_candidates: [
            {
              id: 0,
              path: "src/index.ts",
              export_name: "PublicResult",
              type_name: "Missing",
            },
          ],
        },
        {
          id: 13,
          operation: "type-coupling",
          entry_points: ["src/index.ts", "src/missing.ts"],
          include_cycles: false,
        },
      ]),
    );

    for (const result of response.results) {
      assert.equal(result.status, "partial");
      assert.equal(result.reason_code, "unknown-entry-point");
      assert.deepEqual(result.omissions, [{ reason_code: "unknown-entry-point", count: 1 }]);
    }
    assert.equal(response.results[0].data.private_leak_confirmation.confirmation_complete, false);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 ignores parameter and generic names in public signatures", () => {
  const root = makeProject();
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "package.json", JSON.stringify({ exports: { ".": "./src/index.ts" } }));
    write(root, "src/model.ts", "export interface ExternalModel { id: string }\n");
    write(
      root,
      "src/api.ts",
      [
        'import type { ExternalModel } from "./model";',
        "interface CustomTester { test(value: unknown): boolean }",
        "export type PublicMatchers = {",
        "  match<T>(actual: T, expected: T): boolean;",
        "  customTesters: readonly CustomTester[];",
        "  model: ExternalModel;",
        "}",
        "",
      ].join("\n"),
    );
    write(root, "src/index.ts", 'export type { PublicMatchers } from "./api";\n');

    const response = runSidecar(
      semanticRequest(root, [
        {
          id: 14,
          operation: "api-surface",
          entry_points: ["src/index.ts"],
          private_leak_candidates: [
            {
              id: 3,
              path: "src/api.ts",
              export_name: "PublicMatchers",
              type_name: "CustomTester",
            },
          ],
        },
        {
          id: 15,
          operation: "type-coupling",
          entry_points: ["src/index.ts"],
          include_cycles: true,
        },
      ]),
    );

    const api = response.results[0];
    assert.deepEqual(
      api.data.leaks.map((leak) => leak.private_declaration.local_name),
      ["CustomTester"],
    );
    assert.deepEqual(api.data.private_leak_confirmation, {
      requested_candidate_count: 1,
      confirmation_complete: true,
      confirmed_candidate_ids: [3],
    });
    assert.deepEqual(
      api.data.entries[0].referenced_types.map((reference) => reference.declaration.local_name),
      ["CustomTester", "ExternalModel"],
    );
    const coupling = response.results[1];
    assert.equal(coupling.data.edge_count, 1);
    assert.deepEqual(
      coupling.data.edges.map((edge) => edge.target.local_name),
      ["ExternalModel"],
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 deduplicates API data from overlapping projects", () => {
  const root = makeProject();
  try {
    const config = JSON.stringify({
      compilerOptions: { strict: true },
      include: ["src/**/*.ts"],
    });
    write(root, "tsconfig.build.json", config);
    write(root, "tsconfig.test.json", config);
    write(root, "package.json", JSON.stringify({ exports: { ".": "./src/index.ts" } }));
    write(
      root,
      "src/index.ts",
      [
        "interface Hidden { token: string }",
        "export interface PublicResult { hidden: Hidden }",
        "",
      ].join("\n"),
    );

    const response = runSidecar(
      semanticRequest(
        root,
        [{ id: 16, operation: "api-surface", entry_points: ["src/index.ts"] }],
        { projects: ["tsconfig.build.json", "tsconfig.test.json"] },
      ),
    );

    const api = response.results[0];
    assert.equal(api.data.total_export_count, 1);
    assert.equal(api.data.total_entry_count, 1);
    assert.equal(api.data.total_public_signature_edge_count, 1);
    assert.equal(api.data.total_leak_count, 1);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("api-surface excludes types exported from their declaring module and indirect cross-file leaks", () => {
  const root = makeProject();
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "package.json", JSON.stringify({ exports: { ".": "./src/index.ts" } }));
    write(root, "src/subject.ts", "export type Subject<T> = { value: T };\n");
    write(
      root,
      "src/form.ts",
      [
        'import type { Subject } from "./subject";',
        "type AsyncDefaultValues<T> = () => Promise<T>;",
        "type LocalAliased = { tag: string };",
        "export type { LocalAliased as PublicAliased };",
        "export type FormState<T> = { value: T };",
        "export type UseFormProps<T> = {",
        "  defaultValues?: AsyncDefaultValues<T>;",
        "  state?: FormState<T>;",
        "  subject?: Subject<T>;",
        "  aliased?: LocalAliased;",
        "};",
        "",
      ].join("\n"),
    );
    write(
      root,
      "src/formState.ts",
      [
        'import type { FormState as FormStateType } from "./form";',
        "export type FormState<T> = FormStateType<T>;",
        "export const FormState = <T>(value: T): FormState<T> => ({ value });",
        "",
      ].join("\n"),
    );
    write(
      root,
      "src/useForm.ts",
      [
        'import type { UseFormProps } from "./form";',
        "export function useForm<T>(props: UseFormProps<T> = {}): T | undefined {",
        "  return props.state?.value;",
        "}",
        "",
      ].join("\n"),
    );
    write(
      root,
      "src/path.ts",
      [
        "type PathValueImpl<T> = T extends { value: infer V } ? V : never;",
        "export type PathValue<T> = PathValueImpl<T>;",
        "",
      ].join("\n"),
    );
    write(
      root,
      "src/useWatch.ts",
      [
        'import type { PathValue } from "./path";',
        "export function useWatch<T>(input: T): PathValue<T> {",
        "  return input as PathValue<T>;",
        "}",
        "",
      ].join("\n"),
    );
    write(
      root,
      "src/ns.ts",
      [
        "export namespace N {",
        "  export interface PublicMember { x: string }",
        "  interface PrivateMember { y: number }",
        "  export type LeakingMember = PrivateMember;",
        "}",
        "export function useNamespace(t: N.PublicMember, l: N.LeakingMember): void {",
        "  void t;",
        "  void l;",
        "}",
        "",
      ].join("\n"),
    );
    write(
      root,
      "src/index.ts",
      [
        'export { FormState } from "./formState";',
        'export type { UseFormProps } from "./form";',
        'export * from "./path";',
        'export * from "./useForm";',
        'export * from "./useWatch";',
        'export { useNamespace } from "./ns";',
        "",
      ].join("\n"),
    );

    const response = runSidecar(
      semanticRequest(root, [
        {
          id: 17,
          operation: "api-surface",
          entry_points: ["src/index.ts"],
          private_leak_candidates: [
            {
              id: 1,
              path: "src/form.ts",
              export_name: "UseFormProps",
              type_name: "AsyncDefaultValues",
            },
            {
              id: 2,
              path: "src/form.ts",
              export_name: "UseFormProps",
              type_name: "LocalAliased",
            },
            {
              id: 3,
              path: "src/ns.ts",
              export_name: "useNamespace",
              type_name: "PublicMember",
            },
          ],
        },
        {
          id: 18,
          operation: "type-coupling",
          entry_points: ["src/index.ts"],
          include_cycles: false,
        },
      ]),
    );
    const api = response.results[0];
    assert.deepEqual(
      api.data.leaks.map((leak) => ({
        exposed: `${leak.exposed_symbol.path}:${leak.exposed_symbol.exported_name}`,
        privateType: `${leak.private_declaration.path}:${leak.private_declaration.local_name}`,
      })),
      [
        {
          exposed: "src/form.ts:UseFormProps",
          privateType: "src/form.ts:AsyncDefaultValues",
        },
        {
          exposed: "src/ns.ts:useNamespace",
          privateType: "src/ns.ts:PrivateMember",
        },
        {
          exposed: "src/path.ts:PathValue",
          privateType: "src/path.ts:PathValueImpl",
        },
      ],
    );
    assert.deepEqual(api.data.private_leak_confirmation, {
      requested_candidate_count: 3,
      confirmation_complete: true,
      confirmed_candidate_ids: [1],
    });
    const coupling = response.results[1];
    assert.ok(
      coupling.data.files.some(
        (entry) => entry.path === "src/form.ts" && entry.outgoing_files.includes("src/subject.ts"),
      ),
      "exported cross-file types must remain in public-signature coupling edges",
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 reports symbol-use outcomes per selected project", () => {
  const root = makeProject();
  try {
    const usedSource = "export const used = 1;\n";
    const unusedSource = "export const unused = 2;\n";
    write(
      root,
      "packages/used/tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(
      root,
      "packages/unused/tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "packages/used/src/value.ts", usedSource);
    write(
      root,
      "packages/used/src/consumer.ts",
      'import { used } from "./value";\nexport const result = used;\n',
    );
    write(root, "packages/unused/src/value.ts", unusedSource);
    const response = runSidecar(
      semanticRequest(
        root,
        [
          {
            id: 17,
            operation: "symbol-use",
            symbol: symbolIdentity({
              source: usedSource,
              marker: "used",
              file: "packages/used/src/value.ts",
              namespace: "value",
              declarationKind: "export",
              exportedName: "used",
            }),
          },
          {
            id: 18,
            operation: "symbol-use",
            symbol: symbolIdentity({
              source: unusedSource,
              marker: "unused",
              file: "packages/unused/src/value.ts",
              namespace: "value",
              declarationKind: "export",
              exportedName: "unused",
            }),
          },
        ],
        {
          projects: ["packages/used/tsconfig.json", "packages/unused/tsconfig.json"],
        },
      ),
    );

    assert.deepEqual(
      response.projects.map(({ config, status, reason_code }) => ({
        config,
        status,
        reason_code,
      })),
      [
        {
          config: "packages/unused/tsconfig.json",
          status: "complete",
          reason_code: null,
        },
        {
          config: "packages/used/tsconfig.json",
          status: "complete",
          reason_code: null,
        },
      ],
    );
    assert.deepEqual(
      response.results.map(({ assertion, projects }) => ({ assertion, projects })),
      [
        {
          assertion: "confirmed-used",
          projects: ["packages/used/tsconfig.json"],
        },
        {
          assertion: "confirmed-no-static-references",
          projects: ["packages/unused/tsconfig.json"],
        },
      ],
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 marks a project unavailable when an assigned symbol cannot be resolved", () => {
  const root = makeProject();
  try {
    const source = "export const value = 1;\n";
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/value.ts", source);
    const response = runSidecar(
      semanticRequest(root, [
        {
          id: 19,
          operation: "symbol-use",
          symbol: symbolIdentity({
            source,
            marker: "value",
            file: "src/value.ts",
            namespace: "value",
            declarationKind: "export",
            exportedName: "missing",
          }),
        },
      ]),
    );

    assert.equal(response.results[0].reason_code, "unknown-symbol");
    assert.deepEqual(response.results[0].projects, ["tsconfig.json"]);
    assert.equal(response.projects[0].status, "unavailable");
    assert.equal(response.projects[0].reason_code, "unknown-symbol");
    assert.equal("candidate_count" in response.projects[0], false);
    assert.equal("abstained_count" in response.projects[0], false);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 discovers public entry points from a nested package project", () => {
  const root = makeProject();
  try {
    write(
      root,
      "packages/lib/tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(
      root,
      "packages/lib/package.json",
      JSON.stringify({
        name: "@fixture/lib",
        exports: { ".": { types: "./dist/index.d.ts", default: "./dist/index.js" } },
      }),
    );
    write(root, "packages/lib/src/model.ts", "export interface Model { id: string }\n");
    write(
      root,
      "packages/lib/src/api.ts",
      [
        'import type { Model } from "./model";',
        "interface Hidden { token: string }",
        "export interface PublicResult { hidden: Hidden; model: Model }",
        "",
      ].join("\n"),
    );
    write(root, "packages/lib/src/index.ts", 'export type { PublicResult } from "./api";\n');

    const response = runSidecar(
      semanticRequest(
        root,
        [
          { id: 12, operation: "api-surface", entry_points: [] },
          {
            id: 13,
            operation: "type-coupling",
            entry_points: [],
            include_cycles: true,
          },
        ],
        { projects: ["packages/lib/tsconfig.json"] },
      ),
    );

    assert.equal(response.results[0].assertion, "leak-confirmed");
    assert.equal(response.results[1].assertion, "coupling-found");
    assert.equal(response.results[1].data.edge_count, 1);
    assert.equal(response.results[1].data.files_analyzed, 3);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 finds semantic consumers and tests across selected projects", () => {
  const root = makeProject();
  try {
    const source = "export const execute = (): string => 'ok';\n";
    write(
      root,
      "packages/lib/tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(
      root,
      "packages/app/tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "packages/lib/src/service.ts", source);
    write(
      root,
      "packages/app/src/consumer.ts",
      'import { execute } from "../../lib/src/service";\nexport const result = execute();\n',
    );
    write(
      root,
      "packages/app/src/consumer.test.ts",
      'import { result } from "./consumer";\nvoid result;\n',
    );
    const symbol = symbolIdentity({
      source,
      marker: "execute",
      file: "packages/lib/src/service.ts",
      namespace: "value",
      declarationKind: "export",
      exportedName: "execute",
      localName: "execute",
    });
    const crossProjectRequest = semanticRequest(
      root,
      [
        { id: 5, operation: "symbol-use", symbol },
        { id: 6, operation: "symbol-trace", symbol },
        { id: 7, operation: "symbol-impact", symbol },
      ],
      { projects: ["packages/lib/tsconfig.json", "packages/app/tsconfig.json"] },
    );
    const response = runSidecar(crossProjectRequest);
    const directAnalysis = analyzeSemanticQueries(parseRequest(crossProjectRequest));
    assert.equal(directAnalysis.referenceScanCount, 0);
    assert.equal(directAnalysis.sourceScanCount, 3);
    assert.equal(response.results[0].assertion, "confirmed-used");
    assert.ok(
      response.results[1].evidence.some((entry) => entry.path === "packages/app/src/consumer.ts"),
    );
    assert.deepEqual(response.results[2].data.direct_consumers, [
      { path: "packages/app/src/consumer.ts", namespace: "value" },
    ]);
    assert.deepEqual(response.results[2].data.targeted_tests, [
      {
        path: "packages/app/src/consumer.test.ts",
        provenance: ["packages/app/src/consumer.test.ts", "packages/app/src/consumer.ts"],
      },
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 reports exact-symbol impact and shortest targeted-test provenance", () => {
  const root = makeProject();
  try {
    const librarySource = "export const run = (value: string): string => value;\n";
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/library.ts", librarySource);
    write(
      root,
      "src/consumer.ts",
      'import { run } from "./library";\nexport const execute = (): string => run("ok");\n',
    );
    write(root, "src/consumer.test.ts", 'import { execute } from "./consumer";\nexecute();\n');
    write(root, "src/unrelated.test.ts", 'import "./library";\n');
    const run = symbolIdentity({
      source: librarySource,
      marker: "run",
      file: "src/library.ts",
      namespace: "value",
      declarationKind: "variable",
      exportedName: "run",
    });

    const response = runSidecar(
      semanticRequest(root, [{ id: 20, operation: "symbol-impact", symbol: run }]),
    );
    const impact = response.results[0];
    assert.equal(impact.assertion, "consumers-found");
    assert.equal(impact.data.selected_project, "tsconfig.json");
    assert.deepEqual(impact.data.direct_consumers, [
      { path: "src/consumer.ts", namespace: "value" },
    ]);
    assert.deepEqual(impact.data.targeted_tests, [
      {
        path: "src/consumer.test.ts",
        provenance: ["src/consumer.test.ts", "src/consumer.ts"],
      },
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 follows NodeNext JavaScript specifiers through TypeScript re-exports", () => {
  const root = makeProject();
  try {
    const librarySource = "export const run = (value: string): string => value;\n";
    write(
      root,
      "tsconfig.json",
      JSON.stringify({
        compilerOptions: { strict: true, module: "nodenext", moduleResolution: "nodenext" },
        include: ["src/**/*.ts"],
      }),
    );
    write(root, "src/library.ts", librarySource);
    write(
      root,
      "src/consumer.ts",
      'import { run } from "./library.js";\nexport const execute = (): string => run("ok");\n',
    );
    write(root, "src/index.ts", 'export { execute } from "./consumer.js";\n');
    write(root, "src/consumer.test.ts", 'import { execute } from "./index.js";\nexecute();\n');
    write(root, "src/unrelated.test.ts", 'import "./library.js";\n');
    const run = symbolIdentity({
      source: librarySource,
      marker: "run",
      file: "src/library.ts",
      namespace: "value",
      declarationKind: "variable",
      exportedName: "run",
    });

    const response = runSidecar(
      semanticRequest(root, [{ id: 20, operation: "symbol-impact", symbol: run }]),
    );
    const impact = response.results[0];
    assert.deepEqual(impact.data.direct_consumers, [
      { path: "src/consumer.ts", namespace: "value" },
    ]);
    assert.deepEqual(impact.data.transitive_affected_files, [
      {
        path: "src/consumer.test.ts",
        provenance: ["src/consumer.test.ts", "src/index.ts", "src/consumer.ts"],
      },
      { path: "src/index.ts", provenance: ["src/index.ts", "src/consumer.ts"] },
    ]);
    assert.deepEqual(impact.data.targeted_tests, [
      {
        path: "src/consumer.test.ts",
        provenance: ["src/consumer.test.ts", "src/index.ts", "src/consumer.ts"],
      },
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 includes a direct test consumer in targeted tests", () => {
  const root = makeProject();
  try {
    const librarySource = "export const run = (value: string): string => value;\n";
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/library.ts", librarySource);
    write(root, "src/library.test.ts", 'import { run } from "./library";\nrun("ok");\n');
    const run = symbolIdentity({
      source: librarySource,
      marker: "run",
      file: "src/library.ts",
      namespace: "value",
      declarationKind: "variable",
      exportedName: "run",
    });

    const response = runSidecar(
      semanticRequest(root, [{ id: 21, operation: "symbol-impact", symbol: run }]),
    );
    const impact = response.results[0];
    assert.deepEqual(impact.data.direct_consumers, [
      { path: "src/library.test.ts", namespace: "value" },
    ]);
    assert.deepEqual(impact.data.targeted_tests, [
      {
        path: "src/library.test.ts",
        provenance: ["src/library.test.ts"],
      },
    ]);
    assert.equal(impact.data.total_targeted_test_count, 1);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 bounds evidence and exposes omissions, reasons, and actions", () => {
  const root = makeProject();
  try {
    const source = "export const used = 1;\n";
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/value.ts", source);
    write(
      root,
      "src/consumer.ts",
      'import { used } from "./value";\nexport const total = used + used;\n',
    );
    const used = symbolIdentity({
      source,
      marker: "used",
      file: "src/value.ts",
      namespace: "value",
      declarationKind: "variable",
      exportedName: "used",
    });
    const response = runSidecar(
      semanticRequest(root, [{ id: 30, operation: "symbol-trace", symbol: used }], {
        evidenceLimit: 1,
      }),
    );
    const result = response.results[0];
    assert.equal(result.status, "partial");
    assert.equal(result.reason_code, "evidence-limit");
    assert.equal(result.evidence.length, 1);
    assert.ok(result.total_evidence_count > result.evidence.length);
    assert.equal(result.truncated, true);
    assert.deepEqual(result.omissions, [
      { reason_code: "evidence-limit", count: result.total_evidence_count - 1 },
    ]);
    assert.equal(result.actions.length, 1);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 keeps merged value and type namespaces distinct", () => {
  const root = makeProject();
  try {
    const source = [
      "export interface Token { value: string }",
      'export const Token = "runtime";',
      "",
    ].join("\n");
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/token.ts", source);
    write(
      root,
      "src/consumer.ts",
      [
        'import { Token as RuntimeToken, type Token } from "./token";',
        'const typed: Token = { value: "typed" };',
        "export const runtime = RuntimeToken;",
        "export { typed };",
        "",
      ].join("\n"),
    );
    const typeSymbol = symbolIdentity({
      source,
      marker: "Token",
      file: "src/token.ts",
      namespace: "type",
      declarationKind: "interface",
      exportedName: "Token",
    });
    const valueSymbol = symbolIdentity({
      source,
      marker: "Token",
      file: "src/token.ts",
      namespace: "value",
      declarationKind: "variable",
      exportedName: "Token",
      localName: "Token",
    });
    valueSymbol.line = 2;
    valueSymbol.col = Buffer.byteLength("export const ", "utf8");

    const response = runSidecar(
      semanticRequest(root, [
        { id: 40, operation: "symbol-use", symbol: typeSymbol },
        { id: 41, operation: "symbol-use", symbol: valueSymbol },
      ]),
    );
    assert.deepEqual(
      response.results.map((result) => result.assertion),
      ["confirmed-used", "confirmed-used"],
    );
    assert.ok(
      response.results[0].evidence.every((entry) =>
        ["type-import", "type-reference"].includes(entry.role),
      ),
    );
    assert.ok(
      response.results[1].evidence.every(
        (entry) => !["type-import", "type-reference"].includes(entry.role),
      ),
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 resolves namespace export surfaces in both namespaces", () => {
  const root = makeProject();
  try {
    const barrelSource = 'export * as ns from "./source";\n';
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(
      root,
      "src/source.ts",
      "export interface Shape { size: number }\nexport const value = 1;\n",
    );
    write(root, "src/barrel.ts", barrelSource);
    write(
      root,
      "src/consumer.ts",
      [
        'import { ns } from "./barrel";',
        "export const current = ns.value;",
        "export type CurrentShape = ns.Shape;",
        "",
      ].join("\n"),
    );
    const namespaceExport = (namespace) =>
      symbolIdentity({
        source: barrelSource,
        marker: "export",
        file: "src/barrel.ts",
        namespace,
        declarationKind: "export",
        exportedName: "ns",
      });

    const response = runSidecar(
      semanticRequest(root, [
        { id: 42, operation: "symbol-impact", symbol: namespaceExport("value") },
        { id: 43, operation: "symbol-impact", symbol: namespaceExport("type") },
      ]),
    );

    assert.deepEqual(
      response.results.map((result) => result.assertion),
      ["consumers-found", "consumers-found"],
    );
    assert.deepEqual(
      response.results.map((result) => result.data.direct_consumers),
      [
        [{ path: "src/consumer.ts", namespace: "value" }],
        [{ path: "src/consumer.ts", namespace: "type" }],
      ],
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 confirms complete closed-world absence of static class-member references", () => {
  const root = makeProject();
  try {
    const source = [
      "class Worker {",
      "  execute(): void {}",
      "}",
      "export const worker = new Worker();",
      "",
    ].join("\n");
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/worker.ts", source);
    const symbol = symbolIdentity({
      source,
      marker: "execute",
      file: "src/worker.ts",
      namespace: "value",
      declarationKind: "class_method",
      exportedName: "execute",
      owner: "Worker",
    });

    const response = runSidecar(
      semanticRequest(root, [{ id: 42, operation: "symbol-use", symbol }]),
    );
    const result = response.results[0];
    assert.equal(result.assertion, "confirmed-no-static-references");
    assert.equal(result.status, "complete");
    assert.equal(result.data.closed_world_eligible, true);
    assert.deepEqual(result.data.owning_projects, ["tsconfig.json"]);
    assert.deepEqual(result.data.contract_relations, []);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 confirms class members read through shorthand destructuring", () => {
  const root = makeProject();
  try {
    const service = [
      "export class Service {",
      "  viaBinding(): void {}",
      "  viaParameter(): void {}",
      "  viaNested(): void {}",
      "  viaLoop(): void {}",
      "  viaAssignment(): void {}",
      "  viaRenamedAssignment(): void {}",
      "  viaDefaultedPattern(): void {}",
      "  viaArrayPattern(): void {}",
      "  viaLoopPattern(): void {}",
      "  viaStringKey(): void {}",
      "  viaComputedStringKey(): void {}",
      "  viaAssignmentStringKey(): void {}",
      "  unused(): void {}",
      "}",
      "",
    ].join("\n");
    const consumer = [
      'import { Service } from "./service";',
      "const service = new Service();",
      "const { viaBinding } = service;",
      "viaBinding();",
      "const run = ({ viaParameter }: Service): void => viaParameter();",
      "run(service);",
      "const { inner: { viaNested } } = { inner: service };",
      "viaNested();",
      "for (const { viaLoop } of [service]) viaLoop();",
      "let viaAssignment: () => void;",
      "({ viaAssignment } = service);",
      "viaAssignment();",
      "let renamed: () => void;",
      "({ viaRenamedAssignment: renamed } = service);",
      "renamed();",
      "class Other { viaDefaultedPattern(): void {} }",
      "let viaDefaultedPattern: () => void;",
      "({ inner: { viaDefaultedPattern } = new Other() } = { inner: service });",
      "viaDefaultedPattern();",
      "let viaArrayPattern: () => void;",
      "[{ viaArrayPattern }] = [service];",
      "let viaLoopPattern: () => void;",
      "for ({ viaLoopPattern } of [service]) viaLoopPattern();",
      'const { "viaStringKey": viaString } = service;',
      'const { ["viaComputedStringKey"]: viaComputed } = service;',
      "let viaAssigned: () => void;",
      '({ "viaAssignmentStringKey": viaAssigned } = service);',
      "[viaString, viaComputed, viaAssigned].forEach((run) => run());",
      "",
    ].join("\n");
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/service.ts", service);
    write(root, "src/consumer.ts", consumer);
    const names = [
      "viaBinding",
      "viaParameter",
      "viaNested",
      "viaLoop",
      "viaAssignment",
      "viaRenamedAssignment",
      "viaDefaultedPattern",
      "viaArrayPattern",
      "viaLoopPattern",
      "viaStringKey",
      "viaComputedStringKey",
      "viaAssignmentStringKey",
      "unused",
    ];
    const queries = names.map((name, id) => ({
      id,
      operation: "symbol-use",
      framework_contracts: [],
      symbol: symbolIdentity({
        source: service,
        marker: `${name}()`,
        file: "src/service.ts",
        namespace: "value",
        declarationKind: "class_method",
        exportedName: name,
        owner: "Service",
      }),
    }));

    const response = runSidecar(semanticRequest(root, queries));
    const assertions = Object.fromEntries(
      response.results.map((result) => [names[result.query_id], result.assertion]),
    );
    assert.deepEqual(assertions, {
      viaBinding: "confirmed-used",
      viaParameter: "confirmed-used",
      viaNested: "confirmed-used",
      viaLoop: "confirmed-used",
      viaAssignment: "confirmed-used",
      viaRenamedAssignment: "confirmed-used",
      viaDefaultedPattern: "no-confirmed-use",
      viaArrayPattern: "no-confirmed-use",
      viaLoopPattern: "no-confirmed-use",
      viaStringKey: "confirmed-used",
      viaComputedStringKey: "confirmed-used",
      viaAssignmentStringKey: "confirmed-used",
      unused: "confirmed-no-static-references",
    });
    const bindingUse = response.results.find((result) => result.query_id === 0).evidence[0];
    assert.equal(bindingUse.path, "src/consumer.ts");
    assert.equal(bindingUse.line, utf8Position(consumer, "viaBinding }").line);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 confirms exports read through shorthand properties and destructuring", () => {
  const root = makeProject();
  try {
    const source = [
      "export const shorty = 1;",
      "export const aliased = 2;",
      "export const destructured = 3;",
      "export const renamed = 4;",
      "export const unused = 5;",
      "",
    ].join("\n");
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/values.ts", source);
    write(
      root,
      "src/consumer.ts",
      [
        'import { shorty, aliased as local, unused } from "./values";',
        'import * as values from "./values";',
        "export const bag = { shorty, local };",
        "const { destructured } = values;",
        "const { renamed: other } = values;",
        "export const read = [destructured, other];",
        "",
      ].join("\n"),
    );
    const names = ["shorty", "aliased", "destructured", "renamed", "unused"];
    const queries = names.map((name, id) => ({
      id,
      operation: "symbol-use",
      framework_contracts: [],
      symbol: symbolIdentity({
        source,
        marker: name,
        file: "src/values.ts",
        namespace: "value",
        declarationKind: "export",
        exportedName: name,
      }),
    }));

    const response = runSidecar(semanticRequest(root, queries));
    const assertions = Object.fromEntries(
      response.results.map((result) => [names[result.query_id], result.assertion]),
    );
    assert.deepEqual(assertions, {
      shorty: "confirmed-used",
      aliased: "confirmed-used",
      destructured: "confirmed-used",
      renamed: "confirmed-used",
      unused: "confirmed-no-static-references",
    });
    const shortyUse = response.results.find((result) => result.query_id === 0).evidence[0];
    assert.deepEqual([shortyUse.path, shortyUse.line], ["src/consumer.ts", 3]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

// Each case reads the export `x` of its own module through a namespace
// object. A static read credits `x` and keeps the closed-world claim for the
// unused export `y`. An escaping or computed use makes `y` abstain. An opaque
// use also hides the read of `x`.
const NAMESPACE_USE_CASES = [
  ["assignment-shorthand", "let x = 0;\n({ x } = ns);\nexport const out = x;", "static"],
  ["assignment-renamed", "let v = 0;\n({ x: v } = ns);\nexport const out = v;", "static"],
  ["string-key", 'const { "x": v } = ns;\nexport const out = v;', "static"],
  ["computed-string-key", 'const { ["x"]: v } = ns;\nexport const out = v;', "static"],
  ["parameter-default", "export function read({ x } = ns) { return x; }", "static"],
  ["typed-parameter", "export const read = ({ x }: typeof ns) => x;", "static"],
  ["parenthesized", "const { x } = (ns);\nexport const out = x;", "static"],
  ["as-expression", "const { x } = ns as typeof ns;\nexport const out = x;", "static"],
  ["non-null", "const { x } = ns!;\nexport const out = x;", "static"],
  ["satisfies", "const { x } = ns satisfies object;\nexport const out = x;", "static"],
  ["asserted-member", "export const out = (ns as typeof ns).x;", "static"],
  ["import-equals", 'import m = require("./exp");\nexport const out = m.x;', "static", false],
  ["namespace-export", "export const out = outer.inner.x;", "static", "outer"],
  ["loop-source", "for (const { x } of [ns]) console.log(x);", "escape"],
  ["nested-source", "const { inner: { x } } = { inner: ns };\nexport const out = x;", "escape"],
  ["rest-element", "const { ...r } = ns;\nexport const out = r.x;", "opaque"],
  ["annotated-source", "const { x }: { x: number } = ns;\nexport const out = x;", "escape"],
  [
    "defaulted-source",
    "let x = 0;\n({ a: { x } = ns } = { a: undefined });\nexport const out = x;",
    "opaque",
  ],
  ["typeof-operator", "export const out = [typeof ns, ns.x];", "escape"],
  ["star-reexport", "export const out = [outer.x, outer];", "escape", "star"],
  ["local-alias", "const n2 = ns;\nexport const out = n2.x;", "escape"],
  ["call-argument", "console.log(ns.x, ns);", "escape"],
  ["export-specifier", "export { ns };\nexport const out = ns.x;", "escape"],
  ["default-export", "export default ns;\nexport const out = ns.x;", "escape"],
  ["shorthand-property", "export const bag = { ns };\nexport const out = ns.x;", "escape"],
  ["type-query", "export const out = ns.x;\nexport type Keys = keyof typeof ns;", "static"],
  ["type-alias", "export const out = ns.x;\nexport type Api = typeof ns;", "static"],
  [
    "computed-access",
    "declare const k: keyof typeof ns;\nexport const out = [ns[k], ns.x];",
    "escape",
  ],
  [
    "computed-key",
    'declare const k: "x" | "y";\nconst { [k]: v, x } = ns;\nexport const out = [v, x];',
    "escape",
  ],
  ["namespace-export-escape", "console.log(outer.inner.x, outer.inner);", "escape", "outer"],
  ["outer-escape", "console.log(outer.inner.x, outer);", "escape", "outer"],
  [
    "nested-destructure",
    "const { inner } = outer;\nconsole.log(inner.x, inner);",
    "escape",
    "outer",
  ],
  [
    "nested-parameter",
    "export function read({ inner } = outer) {\n  return [inner.x, inner];\n}",
    "escape",
    "outer",
  ],
  [
    "nested-typed-parameter",
    "export const read = ({ inner }: typeof outer) => [inner.x, inner];",
    "escape",
    "outer",
  ],
  ["nested-element-access", 'console.log(outer.inner.x, outer["inner"]);', "escape", "outer"],
  [
    "renamed-namespace-import",
    'import { inner as q } from "./barrel";\nconsole.log(q.x, q);',
    "escape",
    "named",
  ],
  ["namespace-block", "namespace N {\n  import z = ns;\n  console.log(z.x, z);\n}", "escape"],
  ["dynamic-import-star", 'void import("./barrel");', "opaque", "starOnly"],
  [
    "default-namespace-import",
    'import d from "./barrel";\nconsole.log(d.x, d);',
    "escape",
    "defaultBarrel",
  ],
  [
    "keyed-barrel-destructure",
    "const { z } = outer;\nexport const out = [z, outer.inner.x];",
    "static",
    "outer",
    { "barrel.ts": 'export * as inner from "./exp";\nexport const z = 1;\n' },
  ],
  [
    "keyed-barrel-element",
    'export const out = [outer["z"], outer.inner.x];',
    "static",
    "outer",
    { "barrel.ts": 'export * as inner from "./exp";\nexport const z = 1;\n' },
  ],
  ["dynamic-import-nested", 'void import("./barrel");', "opaque", "named"],
];

const NAMESPACE_IMPORTS = {
  ns: 'import * as ns from "./exp";\n',
  outer: 'import * as outer from "./barrel";\n',
  star: 'import * as outer from "./barrel";\n',
  named: "",
  starOnly: "",
  defaultBarrel: "",
  false: "",
};
const NAMESPACE_BARRELS = {
  outer: "export * as inner",
  star: "export *",
  named: "export * as inner",
  starOnly: "export *",
  defaultBarrel: "export * as default",
};
const NAMESPACE_OUTCOMES = {
  static: ["confirmed-used", "confirmed-no-static-references", null],
  escape: ["confirmed-used", "no-confirmed-use", "dynamic-behavior"],
  opaque: ["no-confirmed-use", "no-confirmed-use", "dynamic-behavior"],
};

// Returns the outcome of `x` and `y` per case: the assertion of `x`, the
// assertion of `y`, and the reason code of `y`.
const namespaceUseOutcomes = (cases, compilerOptions, include) => {
  const root = makeProject();
  try {
    const source = "export const x = 1;\nexport const y = 2;\n";
    write(root, "tsconfig.json", JSON.stringify({ compilerOptions, include }));
    const queries = cases.flatMap(([name, consumer, , importKind = "ns", files = {}]) => {
      const dir = `src/${name}`;
      write(root, `${dir}/exp.ts`, source);
      const barrel = NAMESPACE_BARRELS[importKind];
      if (barrel) write(root, `${dir}/barrel.ts`, `${barrel} from "./exp";\n`);
      write(root, `${dir}/consumer.ts`, `${NAMESPACE_IMPORTS[importKind]}${consumer}\n`);
      Object.entries(files).forEach(([file, contents]) => write(root, `${dir}/${file}`, contents));
      return ["x", "y"].map((exportedName) => ({
        operation: "symbol-use",
        framework_contracts: [],
        symbol: symbolIdentity({
          source,
          marker: `${exportedName} =`,
          file: `${dir}/exp.ts`,
          namespace: "value",
          declarationKind: "export",
          exportedName,
        }),
      }));
    });

    const response = runSidecar(
      semanticRequest(
        root,
        queries.map((query, id) => ({ id, ...query })),
      ),
    );
    return Object.fromEntries(
      cases.map(([name], index) => {
        const [x, y] = [2 * index, 2 * index + 1].map((id) =>
          response.results.find((result) => result.query_id === id),
        );
        return [name, [x.assertion, y.assertion, y.reason_code ?? null]];
      }),
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
};

const expectedNamespaceOutcomes = (cases) =>
  Object.fromEntries(cases.map(([name, , kind]) => [name, NAMESPACE_OUTCOMES[kind]]));

test("protocol v7 never claims closed-world absence for exports behind a namespace use", () => {
  const actual = namespaceUseOutcomes(
    NAMESPACE_USE_CASES,
    { strict: true, module: "preserve", moduleResolution: "bundler" },
    ["src/**/*.ts"],
  );
  assert.deepEqual(actual, expectedNamespaceOutcomes(NAMESPACE_USE_CASES));
});

const COMMONJS_NAMESPACE_USE_CASES = [
  [
    "module-exports-require",
    'import r = require("./r");\nconsole.log(r.x, r);',
    "escape",
    false,
    { "r.js": 'module.exports = require("./exp");\n' },
  ],
  [
    "exports-property-require",
    "export {};",
    "escape",
    false,
    {
      "r.js": 'exports.m = require("./exp");\n',
      "c.js": 'const { m } = require("./r");\nconsole.log(m.x, m);\n',
    },
  ],
  [
    "require-member",
    "export {};",
    "static",
    false,
    { "c.js": 'const m = require("./exp");\nconsole.log(m.x);\n' },
  ],
  [
    "nested-require",
    "export {};",
    "escape",
    false,
    {
      "c.js":
        'function load() {\n  const m = require("./exp");\n  console.log(m.x, m);\n}\nload();\n',
    },
  ],
];

test("protocol v7 never claims closed-world absence for exports behind a CommonJS namespace", () => {
  const actual = namespaceUseOutcomes(
    COMMONJS_NAMESPACE_USE_CASES,
    { strict: true, module: "commonjs", allowJs: true, noEmit: true },
    ["src/**/*.ts", "src/**/*.js"],
  );
  assert.deepEqual(actual, expectedNamespaceOutcomes(COMMONJS_NAMESPACE_USE_CASES));
});

test("protocol v7 preserves required interface, abstract, and inherited contracts", () => {
  const cases = [
    {
      relation: "interface-implementation",
      source: [
        "interface Runnable { execute(): void }",
        "class Worker implements Runnable {",
        "  execute(): void {}",
        "}",
        "export const worker = new Worker();",
        "",
      ].join("\n"),
    },
    {
      relation: "abstract-implementation",
      source: [
        "abstract class Runnable { abstract execute(): void }",
        "class Worker extends Runnable {",
        "  execute(): void {}",
        "}",
        "export const worker = new Worker();",
        "",
      ].join("\n"),
    },
    {
      relation: "override",
      source: [
        "class Runnable { execute(): void {} }",
        "class Worker extends Runnable {",
        "  override execute(): void {}",
        "}",
        "export const worker = new Worker();",
        "",
      ].join("\n"),
    },
    {
      relation: "override",
      source: [
        "abstract class Runnable { execute(): void {} }",
        "class Worker extends Runnable {",
        "  override execute(): void {}",
        "}",
        "export const worker = new Worker();",
        "",
      ].join("\n"),
    },
  ];

  for (const expected of cases) {
    const root = makeProject();
    try {
      write(
        root,
        "tsconfig.json",
        JSON.stringify({
          compilerOptions: { strict: true, noImplicitOverride: true },
          include: ["src/**/*.ts"],
        }),
      );
      write(root, "src/worker.ts", expected.source);
      const symbol = symbolIdentity({
        source: expected.source,
        marker: "execute",
        occurrence: 2,
        file: "src/worker.ts",
        namespace: "value",
        declarationKind: "class_method",
        exportedName: "execute",
        owner: "Worker",
      });
      Object.assign(symbol, utf8Position(expected.source, "execute", 2));

      const response = runSidecar(
        semanticRequest(root, [
          { id: 43, operation: "symbol-use", symbol, framework_contracts: [] },
          { id: 44, operation: "symbol-impact", symbol },
        ]),
      );
      const result = response.results[0];
      assert.equal(result.assertion, "contract-preserved");
      assert.equal(result.data.closed_world_eligible, false);
      assert.equal(result.data.contract_relations[0].relation, expected.relation);
      assert.equal(result.data.contract_relations[0].declaration.local_name, "execute");
      const impact = response.results[1];
      assert.equal(impact.data.confidence, "bounded");
      assert.deepEqual(impact.omissions, [{ reason_code: "virtual-dispatch", count: 1 }]);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  }
});

test("an optional member of a dependency contract is a preserved hook", () => {
  const root = makeProject();
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({
        compilerOptions: { strict: true, module: "esnext", moduleResolution: "bundler" },
        include: ["src/**/*.ts"],
      }),
    );
    write(
      root,
      "node_modules/hooks-lib/package.json",
      JSON.stringify({ name: "hooks-lib", version: "1.0.0", types: "index.d.ts" }),
    );
    write(
      root,
      "node_modules/hooks-lib/index.d.ts",
      "export interface Extension { onLoad?(): void }\n",
    );
    const source = [
      'import type { Extension } from "hooks-lib";',
      "class Worker implements Extension {",
      "  onLoad(): void {}",
      "}",
      "export const worker = new Worker();",
      "",
    ].join("\n");
    write(root, "src/worker.ts", source);
    const symbol = symbolIdentity({
      source,
      marker: "onLoad",
      occurrence: 1,
      file: "src/worker.ts",
      namespace: "value",
      declarationKind: "class_method",
      exportedName: "onLoad",
      owner: "Worker",
    });
    Object.assign(symbol, utf8Position(source, "onLoad", 1));

    const response = runSidecar(
      semanticRequest(root, [{ id: 45, operation: "symbol-use", symbol, framework_contracts: [] }]),
    );
    const result = response.results[0];
    assert.equal(result.assertion, "contract-preserved");
    assert.equal(result.data.closed_world_eligible, false);
    assert.equal(result.data.contract_relations[0].relation, "dependency-hook");
    assert.equal(result.data.contract_relations[0].optional, true);
    assert.ok(!result.omissions.some((omission) => omission.reason_code === "optional-contract"));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("an optional member of a workspace package outside the root is not a hook", () => {
  const workspace = makeProject();
  const root = path.join(workspace, "apps/web");
  const previousScopeRoot = process.env.FALLOW_TYPE_AWARE_SCOPE_ROOT;
  process.env.FALLOW_TYPE_AWARE_SCOPE_ROOT = workspace;
  try {
    write(
      workspace,
      "apps/web/tsconfig.json",
      JSON.stringify({
        compilerOptions: { strict: true, module: "esnext", moduleResolution: "bundler" },
        include: ["src/**/*.ts", "../../packages/lib/**/*.ts"],
      }),
    );
    write(
      workspace,
      "packages/lib/contract.ts",
      "export interface Extension { onLoad?(): void }\n",
    );
    const source = [
      'import type { Extension } from "../../../packages/lib/contract";',
      "class Worker implements Extension {",
      "  onLoad(): void {}",
      "}",
      "export const worker = new Worker();",
      "",
    ].join("\n");
    write(workspace, "apps/web/src/worker.ts", source);
    const symbol = symbolIdentity({
      source,
      marker: "onLoad",
      occurrence: 1,
      file: "src/worker.ts",
      namespace: "value",
      declarationKind: "class_method",
      exportedName: "onLoad",
      owner: "Worker",
    });
    Object.assign(symbol, utf8Position(source, "onLoad", 1));

    const response = runSidecar(
      semanticRequest(root, [{ id: 46, operation: "symbol-use", symbol, framework_contracts: [] }]),
    );
    const result = response.results[0];
    assert.notEqual(result.assertion, "contract-preserved");
    assert.equal(result.data.contract_relations[0].relation, "optional-contract");
  } finally {
    if (previousScopeRoot === undefined) delete process.env.FALLOW_TYPE_AWARE_SCOPE_ROOT;
    else process.env.FALLOW_TYPE_AWARE_SCOPE_ROOT = previousScopeRoot;
    rmSync(workspace, { recursive: true, force: true });
  }
});

test("protocol v7 abstains for optional contracts, decorators, and dynamic member access", () => {
  const cases = [
    {
      reason: "optional-contract",
      source: [
        "interface Runnable { execute?(): void }",
        "class Worker implements Runnable {",
        "  execute(): void {}",
        "}",
        "export const worker = new Worker();",
        "",
      ].join("\n"),
      markerOccurrence: 2,
    },
    {
      reason: "decorated-declaration",
      source: [
        "declare const Register: MethodDecorator;",
        "class Worker {",
        "  @Register",
        "  execute(): void {}",
        "}",
        "export const worker = new Worker();",
        "",
      ].join("\n"),
      markerOccurrence: 1,
      experimentalDecorators: true,
    },
    {
      reason: "dynamic-member-access",
      source: [
        "class Worker {",
        "  execute(): void {}",
        "}",
        "const worker = new Worker();",
        'const key: keyof Worker = Math.random() ? "execute" : "execute";',
        "worker[key]();",
        "export { worker };",
        "",
      ].join("\n"),
      markerOccurrence: 1,
    },
    {
      reason: "dynamic-member-access",
      source: [
        "class Worker {",
        "  execute(): void {}",
        "}",
        "declare const key: keyof Worker;",
        "const { [key]: run } = new Worker();",
        "export { run };",
        "",
      ].join("\n"),
      markerOccurrence: 1,
    },
    {
      reason: "dynamic-member-access",
      source: [
        "class Worker {",
        "  execute(): void {}",
        "}",
        "declare const key: keyof Worker;",
        "let run: () => void = () => {};",
        "({ [key]: run } = new Worker());",
        "export { run };",
        "",
      ].join("\n"),
      markerOccurrence: 1,
    },
    {
      reason: "abstract-declaration",
      source: ["export abstract class Worker {", "  abstract execute(): void;", "}", ""].join("\n"),
      markerOccurrence: 1,
    },
    {
      reason: "overload-set",
      source: [
        "class Worker {",
        "  execute(value: string): void;",
        "  execute(value: number): void;",
        "  execute(value: string | number): void { console.log(value); }",
        "}",
        "export const worker = new Worker();",
        "",
      ].join("\n"),
      markerOccurrence: 1,
    },
  ];

  for (const expected of cases) {
    const root = makeProject();
    try {
      write(
        root,
        "tsconfig.json",
        JSON.stringify({
          compilerOptions: {
            strict: true,
            experimentalDecorators: expected.experimentalDecorators ?? false,
          },
          include: ["src/**/*.ts"],
        }),
      );
      write(root, "src/worker.ts", expected.source);
      const symbol = symbolIdentity({
        source: expected.source,
        marker: "execute",
        file: "src/worker.ts",
        namespace: "value",
        declarationKind: "class_method",
        exportedName: "execute",
        owner: "Worker",
      });
      Object.assign(symbol, utf8Position(expected.source, "execute", expected.markerOccurrence));

      const response = runSidecar(
        semanticRequest(root, [{ id: 44, operation: "symbol-use", symbol }]),
      );
      const result = response.results[0];
      assert.equal(result.assertion, "no-confirmed-use");
      assert.equal(result.status, "partial");
      assert.equal(result.reason_code, expected.reason);
      assert.equal(result.data.closed_world_eligible, false);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  }
});

test("leading comments emit edit_blockers without downgrading semantic completeness", () => {
  const cases = [
    {
      file: "src/lib.ts",
      source: [
        "export const live = 1;",
        "/** Documented helper. */",
        "export function docUnused(): number { return 2; }",
        "",
      ].join("\n"),
      marker: "docUnused",
      declarationKind: "export",
      exportedName: "docUnused",
      expectedBlockers: ["attached-comment"],
      expectedFixEligibleCount: 0,
    },
    {
      file: "src/const-lib.ts",
      source: ["/** Documented constant. */", "export const docConst = 1;", ""].join("\n"),
      marker: "docConst",
      declarationKind: "export",
      exportedName: "docConst",
      expectedBlockers: ["attached-comment"],
      expectedFixEligibleCount: 0,
    },
    {
      file: "src/worker.ts",
      source: [
        "class Worker {",
        "  /** Registered by the host application. */",
        "  execute(): void {}",
        "}",
        "export const worker = new Worker();",
        "",
      ].join("\n"),
      marker: "execute",
      declarationKind: "class_method",
      exportedName: "execute",
      owner: "Worker",
      expectedBlockers: ["attached-comment"],
      expectedFixEligibleCount: 0,
    },
    {
      file: "src/clean-worker.ts",
      source: [
        "class Worker {",
        "  execute(): void {}",
        "}",
        "export const worker = new Worker();",
        "",
      ].join("\n"),
      marker: "execute",
      declarationKind: "class_method",
      exportedName: "execute",
      owner: "Worker",
      expectedBlockers: [],
      expectedFixEligibleCount: 1,
    },
  ];

  for (const item of cases) {
    const root = makeProject();
    try {
      write(
        root,
        "tsconfig.json",
        JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
      );
      write(root, item.file, item.source);
      const symbol = symbolIdentity({
        source: item.source,
        marker: item.marker,
        file: item.file,
        namespace: "value",
        declarationKind: item.declarationKind,
        exportedName: item.exportedName,
        owner: item.owner,
      });

      const response = runSidecar(
        semanticRequest(root, [{ id: 45, operation: "symbol-use", symbol }]),
      );
      const result = response.results[0];
      assert.equal(result.status, "complete");
      assert.equal(result.assertion, "confirmed-no-static-references");
      assert.equal(result.reason_code, null);
      assert.deepEqual(result.omissions, []);
      assert.equal(result.data.closed_world_eligible, true);
      assert.deepEqual(result.data.edit_blockers, item.expectedBlockers);
      assert.deepEqual(result.projects, ["tsconfig.json"]);
      assert.equal(response.projects[0].status, "complete");
      assert.equal("fix_eligible_count" in response.projects[0], false);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  }
});

test("leading comment edit_blockers cover namespace exports, overloads, and skip previous-line trailing comments", () => {
  const root = makeProject();
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({
        compilerOptions: {
          strict: true,
          module: "ESNext",
          moduleResolution: "bundler",
          allowImportingTsExtensions: true,
          noEmit: true,
        },
        include: ["src/**/*.ts"],
      }),
    );
    const libSource = [
      "// File header comment on target module.",
      "export const item = 1;",
      "",
    ].join("\n");
    const barrelSource = [
      "/** Public namespace. */",
      'export * as docNs from "./library.ts";',
      'export * as cleanNs from "./library.ts";',
      "",
    ].join("\n");
    const overloadSource = [
      "export function format(value: string): string;",
      "/** Documented middle overload. */",
      "export function format(value: number): string;",
      "export function format(value: string | number): string { return String(value); }",
      "",
    ].join("\n");
    const trailingSource = [
      "export const value = 1; // value annotation",
      "export const clean = 2;",
      "",
    ].join("\n");
    write(root, "src/library.ts", libSource);
    write(root, "src/barrel.ts", barrelSource);
    write(root, "src/overloads.ts", overloadSource);
    write(root, "src/trailing.ts", trailingSource);

    const docNs = symbolIdentity({
      source: barrelSource,
      marker: "docNs",
      file: "src/barrel.ts",
      namespace: "value",
      declarationKind: "export",
      exportedName: "docNs",
      localName: "docNs",
    });
    const cleanNs = symbolIdentity({
      source: barrelSource,
      marker: "cleanNs",
      file: "src/barrel.ts",
      namespace: "value",
      declarationKind: "export",
      exportedName: "cleanNs",
      localName: "cleanNs",
    });
    const firstOverload = symbolIdentity({
      source: overloadSource,
      marker: "format",
      file: "src/overloads.ts",
      namespace: "value",
      declarationKind: "export",
      exportedName: "format",
      localName: "format",
    });
    Object.assign(firstOverload, utf8Position(overloadSource, "format", 1));
    const middleOverload = {
      ...firstOverload,
      ...utf8Position(overloadSource, "format", 2),
    };
    const implOverload = {
      ...firstOverload,
      ...utf8Position(overloadSource, "format", 3),
    };
    const cleanConst = symbolIdentity({
      source: trailingSource,
      marker: "clean",
      file: "src/trailing.ts",
      namespace: "value",
      declarationKind: "export",
      exportedName: "clean",
      localName: "clean",
    });

    const response = runSidecar(
      semanticRequest(root, [
        { id: 1, operation: "symbol-use", symbol: docNs },
        { id: 2, operation: "symbol-use", symbol: cleanNs },
        { id: 3, operation: "symbol-use", symbol: firstOverload },
        { id: 4, operation: "symbol-use", symbol: middleOverload },
        { id: 5, operation: "symbol-use", symbol: implOverload },
        { id: 6, operation: "symbol-use", symbol: cleanConst },
      ]),
    );
    const byId = new Map(response.results.map((r) => [r.query_id, r]));
    for (const r of response.results) {
      assert.equal(r.status, "complete");
      assert.equal(r.assertion, "confirmed-no-static-references");
    }
    assert.deepEqual(byId.get(1).data.edit_blockers, ["attached-comment"]);
    assert.deepEqual(byId.get(2).data.edit_blockers, []);
    assert.deepEqual(byId.get(3).data.edit_blockers, ["attached-comment"]);
    assert.deepEqual(byId.get(4).data.edit_blockers, ["attached-comment"]);
    assert.deepEqual(byId.get(5).data.edit_blockers, ["attached-comment"]);
    assert.deepEqual(byId.get(6).data.edit_blockers, []);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 fails closed for an unknown exact symbol identity", () => {
  const root = makeProject();
  try {
    const source = "export const known = 1;\n";
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/value.ts", source);
    const identity = symbolIdentity({
      source,
      marker: "known",
      file: "src/value.ts",
      namespace: "value",
      declarationKind: "variable",
      exportedName: "wrong-export-name",
      localName: "known",
    });
    const response = runSidecar(
      semanticRequest(root, [{ id: 50, operation: "symbol-use", symbol: identity }]),
    );
    assert.deepEqual(response.results[0], {
      query_id: 50,
      operation: "symbol-use",
      assertion: "no-confirmed-use",
      status: "unavailable",
      reason_code: "unknown-symbol",
      actions: ["Refresh the syntactic result and retry with its exact declaration identity."],
      evidence: [],
      total_evidence_count: 0,
      truncated: false,
      omissions: [{ reason_code: "unknown-symbol", count: 1 }],
      projects: ["tsconfig.json"],
      failed_projects: ["tsconfig.json"],
      data: {},
    });
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 counts reads, not import and re-export declarations", () => {
  const cases = [
    {
      name: "unread import",
      source: "export const helper = 1;\n",
      bridge: 'import { helper } from "./source";\nexport const entry = 1;\n',
      expected: "confirmed-no-static-references",
    },
    {
      name: "read import",
      source: "export const helper = 1;\n",
      bridge: 'import { helper } from "./source";\nexport const entry = helper;\n',
      expected: "confirmed-used",
    },
  ];

  for (const expected of cases) {
    const root = makeProject();
    try {
      write(
        root,
        "tsconfig.json",
        JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
      );
      write(root, "src/source.ts", expected.source);
      write(root, "src/index.ts", expected.bridge);
      const identity = symbolIdentity({
        source: expected.source,
        marker: "helper",
        file: "src/source.ts",
        namespace: "value",
        declarationKind: "export",
        exportedName: "helper",
        localName: "helper",
      });

      const response = runSidecar(
        semanticRequest(root, [{ id: 51, operation: "symbol-use", symbol: identity }]),
      );
      const result = response.results[0];
      assert.equal(result.assertion, expected.expected, expected.name);
      if (expected.expected === "confirmed-used") {
        assert.equal(result.total_evidence_count, 1, expected.name);
        assert.equal(result.evidence[0].line, 2, expected.name);
      }
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  }
});

test("protocol v7 ignores dangling re-export declarations but credits their consumers", () => {
  const cases = [
    {
      name: "single dangling barrel",
      barrels: [["src/barrel.ts", 'export { helper } from "./source";\n']],
      consumer: undefined,
      expected: "confirmed-no-static-references",
    },
    {
      name: "multiple dangling barrels",
      barrels: [
        ["src/first.ts", 'export { helper } from "./source";\n'],
        ["src/second.ts", 'export { helper } from "./source";\n'],
      ],
      consumer: undefined,
      expected: "confirmed-no-static-references",
    },
    {
      name: "consumer through barrel",
      barrels: [["src/barrel.ts", 'export { helper } from "./source";\n']],
      consumer: 'import { helper } from "./barrel";\nexport const used = helper;\n',
      expected: "confirmed-used",
    },
  ];

  for (const expected of cases) {
    const root = makeProject();
    try {
      const source = "export const helper = 1;\n";
      write(
        root,
        "tsconfig.json",
        JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
      );
      write(root, "src/source.ts", source);
      expected.barrels.forEach(([file, contents]) => write(root, file, contents));
      if (expected.consumer) write(root, "src/consumer.ts", expected.consumer);
      const identity = symbolIdentity({
        source,
        marker: "helper",
        file: "src/source.ts",
        namespace: "value",
        declarationKind: "export",
        exportedName: "helper",
        localName: "helper",
      });

      const response = runSidecar(
        semanticRequest(root, [{ id: 52, operation: "symbol-use", symbol: identity }]),
      );
      const result = response.results[0];
      assert.equal(result.assertion, expected.expected, expected.name);
      if (expected.consumer) {
        assert.deepEqual(
          result.evidence.map((entry) => entry.path),
          ["src/consumer.ts"],
          expected.name,
        );
      } else {
        assert.equal(result.total_evidence_count, 0, expected.name);
      }
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  }
});

test("protocol v7 keeps distinct type and value declarations isolated", () => {
  const root = makeProject();
  try {
    const source = "export type Foo = number;\nexport const Foo = 1;\n";
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/source.ts", source);
    write(root, "src/index.ts", 'import type { Foo } from "./source";\nexport type Used = Foo;\n');
    const identity = symbolIdentity({
      source,
      marker: "Foo",
      occurrence: 2,
      file: "src/source.ts",
      namespace: "value",
      declarationKind: "export",
      exportedName: "Foo",
      localName: "Foo",
    });
    Object.assign(identity, utf8Position(source, "Foo", 2));

    const response = runSidecar(
      semanticRequest(root, [{ id: 52, operation: "symbol-use", symbol: identity }]),
    );
    assert.equal(response.results[0].assertion, "confirmed-no-static-references");
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 proves cross-lane and namespace-qualified reads in one scan", () => {
  const root = makeProject();
  try {
    const valueSource = "export const helper = 1;\n";
    const typeSource = "export interface Shape { value: number }\n";
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/value.ts", valueSource);
    write(root, "src/shape.ts", typeSource);
    write(
      root,
      "src/index.ts",
      [
        'import type { helper } from "./value";',
        'import * as shapes from "./shape";',
        "export type Value = typeof helper;",
        "export type Model = shapes.Shape;",
        "",
      ].join("\n"),
    );
    const requestValue = semanticRequest(root, [
      {
        id: 53,
        operation: "symbol-use",
        symbol: symbolIdentity({
          source: valueSource,
          marker: "helper",
          file: "src/value.ts",
          namespace: "value",
          declarationKind: "export",
          exportedName: "helper",
          localName: "helper",
        }),
      },
      {
        id: 54,
        operation: "symbol-trace",
        symbol: symbolIdentity({
          source: typeSource,
          marker: "Shape",
          file: "src/shape.ts",
          namespace: "type",
          declarationKind: "export",
          exportedName: "Shape",
          localName: "Shape",
        }),
      },
    ]);

    const response = runSidecar(requestValue);
    const directAnalysis = analyzeSemanticQueries(parseRequest(requestValue));
    assert.equal(response.results[0].assertion, "confirmed-used");
    assert.equal(response.results[0].evidence[0].namespace, "value");
    assert.equal(response.results[1].assertion, "references-found");
    assert.equal(response.results[1].evidence[0].path, "src/index.ts");
    assert.equal(response.results[1].evidence[0].namespace, "type");
    assert.equal(directAnalysis.sourceScanCount, 3);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 resolves a generic export identity through an alias", () => {
  const root = makeProject();
  try {
    const source = "const original = 1;\nexport { original as publicName };\n";
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/value.ts", source);
    write(
      root,
      "src/consumer.ts",
      'import { publicName } from "./value";\nexport const used = publicName;\n',
    );
    const identity = symbolIdentity({
      source,
      marker: "publicName",
      file: "src/value.ts",
      namespace: "value",
      declarationKind: "export",
      exportedName: "publicName",
      localName: "publicName",
    });
    const response = runSidecar(
      semanticRequest(root, [{ id: 60, operation: "symbol-use", symbol: identity }]),
    );
    const result = response.results[0];
    assert.equal(result.assertion, "confirmed-used");
    assert.equal(result.data.symbol.declaration_kind, "export");
    assert.equal(result.data.symbol.exported_name, "publicName");
    assert.equal(result.data.symbol.local_name, "publicName");
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 resolves an import type through a renamed non-type barrel export", () => {
  const root = makeProject();
  try {
    const barrelSource = 'export { Api as PublicApi } from "./source";\n';
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/source.ts", "export interface Api<T> { value: T }\n");
    write(root, "src/barrel.ts", barrelSource);
    write(
      root,
      "src/consumer.ts",
      'type Used = import("./barrel").PublicApi<string>;\nexport const used: Used = { value: "ok" };\n',
    );
    const identity = symbolIdentity({
      source: barrelSource,
      marker: "PublicApi",
      file: "src/barrel.ts",
      namespace: "value",
      declarationKind: "export",
      exportedName: "PublicApi",
      localName: "PublicApi",
    });

    const requestValue = semanticRequest(root, [
      { id: 66, operation: "symbol-use", symbol: identity },
      { id: 67, operation: "symbol-trace", symbol: identity },
    ]);
    const response = runSidecar(requestValue);
    const directAnalysis = analyzeSemanticQueries(parseRequest(requestValue));

    assert.equal(response.results[0].assertion, "confirmed-used");
    assert.equal(response.results[0].data.symbol.namespace, "value");
    assert.equal(response.results[0].evidence[0].namespace, "type");
    assert.equal(response.results[0].evidence[0].role, "type-reference");
    assert.ok(response.results[1].evidence.some((entry) => entry.path === "src/consumer.ts"));
    assert.equal(directAnalysis.sourceScanCount, 3);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 resolves typeof import for both halves of a declaration merge", () => {
  const root = makeProject();
  try {
    const source = [
      "export interface Merged { id: string }",
      "export namespace Merged { export const kind = 'merged' }",
      "",
    ].join("\n");
    const barrelSource = 'export { Merged as PublicMerged } from "./source";\n';
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/source.ts", source);
    write(root, "src/barrel.ts", barrelSource);
    write(
      root,
      "src/consumer.ts",
      'type Used = typeof import("./barrel").PublicMerged;\nexport const kind: Used["kind"] = "merged";\n',
    );
    const barrelIdentity = symbolIdentity({
      source: barrelSource,
      marker: "PublicMerged",
      file: "src/barrel.ts",
      namespace: "value",
      declarationKind: "export",
      exportedName: "PublicMerged",
      localName: "PublicMerged",
    });
    const sourceIdentity = symbolIdentity({
      source,
      marker: "Merged",
      file: "src/source.ts",
      namespace: "value",
      declarationKind: "export",
      exportedName: "Merged",
      localName: "Merged",
    });
    Object.assign(sourceIdentity, utf8Position(source, "Merged", 2));

    const response = runSidecar(
      semanticRequest(root, [
        { id: 68, operation: "symbol-use", symbol: barrelIdentity },
        { id: 69, operation: "symbol-use", symbol: sourceIdentity },
      ]),
    );

    assert.equal(response.results[0].assertion, "confirmed-used");
    assert.equal(response.results[0].evidence[0].namespace, "value");
    assert.equal(response.results[1].assertion, "confirmed-used");
    assert.deepEqual(
      response.results[1].evidence.map((entry) => entry.path),
      ["src/consumer.ts"],
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 credits a dynamic import destructure and abstains for its siblings", () => {
  const root = makeProject();
  try {
    const source = "export const runtimeValue = 1;\nexport const siblingValue = 2;\n";
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/source.ts", source);
    write(
      root,
      "src/consumer.ts",
      'void import("./source").then(({ runtimeValue }) => runtimeValue);\n',
    );
    const queries = ["runtimeValue", "siblingValue"].map((name, index) => ({
      id: 70 + index,
      operation: "symbol-use",
      symbol: symbolIdentity({
        source,
        marker: name,
        file: "src/source.ts",
        namespace: "value",
        declarationKind: "export",
        exportedName: name,
      }),
    }));

    const response = runSidecar(semanticRequest(root, queries));
    const [read, sibling] = [70, 71].map((id) =>
      response.results.find((result) => result.query_id === id),
    );

    assert.equal(read.assertion, "confirmed-used");
    assert.equal(sibling.assertion, "no-confirmed-use");
    assert.equal(sibling.status, "partial");
    assert.equal(sibling.reason_code, "dynamic-behavior");
    assert.equal(sibling.data.closed_world_eligible, false);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 abstains when a non-literal dynamic import may consume an export", () => {
  const root = makeProject();
  try {
    const source = "export const runtimeValue = 1;\n";
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/source.ts", source);
    write(root, "src/consumer.ts", 'const modulePath = "./source";\nvoid import(modulePath);\n');
    const identity = symbolIdentity({
      source,
      marker: "runtimeValue",
      file: "src/source.ts",
      namespace: "value",
      declarationKind: "export",
      exportedName: "runtimeValue",
      localName: "runtimeValue",
    });

    const response = runSidecar(
      semanticRequest(root, [{ id: 71, operation: "symbol-use", symbol: identity }]),
    );
    const result = response.results[0];

    assert.equal(result.assertion, "no-confirmed-use");
    assert.equal(result.status, "partial");
    assert.equal(result.reason_code, "dynamic-behavior");
    assert.equal(result.data.closed_world_eligible, false);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 scopes literal dynamic import uncertainty to its module", () => {
  const root = makeProject();
  try {
    const importedSource = "export const importedValue = 1;\n";
    const staticSource = "export const staticValue = 2;\n";
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/imported.ts", importedSource);
    write(root, "src/static.ts", staticSource);
    write(root, "src/consumer.ts", 'void import("./imported");\n');

    const response = runSidecar(
      semanticRequest(root, [
        {
          id: 72,
          operation: "symbol-use",
          symbol: symbolIdentity({
            source: importedSource,
            marker: "importedValue",
            file: "src/imported.ts",
            namespace: "value",
            declarationKind: "export",
            exportedName: "importedValue",
            localName: "importedValue",
          }),
        },
        {
          id: 73,
          operation: "symbol-use",
          symbol: symbolIdentity({
            source: staticSource,
            marker: "staticValue",
            file: "src/static.ts",
            namespace: "value",
            declarationKind: "export",
            exportedName: "staticValue",
            localName: "staticValue",
          }),
        },
      ]),
    );

    assert.equal(response.results[0].status, "partial");
    assert.equal(response.results[0].reason_code, "dynamic-behavior");
    assert.equal(response.results[1].status, "complete");
    assert.equal(response.results[1].assertion, "confirmed-no-static-references");
    assert.equal(response.results[1].data.closed_world_eligible, true);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 does not count same-module references as export use", () => {
  const root = makeProject();
  try {
    const source = [
      "export const locallyUsed = 1;",
      "export const localResult = locallyUsed + 1;",
      "",
    ].join("\n");
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/value.ts", source);
    const identity = symbolIdentity({
      source,
      marker: "locallyUsed",
      file: "src/value.ts",
      namespace: "value",
      declarationKind: "export",
      exportedName: "locallyUsed",
      localName: "locallyUsed",
    });

    const response = runSidecar(
      semanticRequest(root, [{ id: 61, operation: "symbol-use", symbol: identity }]),
    );

    assert.equal(response.results[0].assertion, "confirmed-no-static-references");
    assert.equal(response.results[0].total_evidence_count, 0);
    assert.deepEqual(response.results[0].projects, ["tsconfig.json"]);
    assert.equal(response.projects[0].status, "complete");
    assert.equal("no_static_references_count" in response.projects[0], false);
    assert.equal("fix_eligible_count" in response.projects[0], false);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 keeps an unused barrel alias distinct from its used source export", () => {
  const root = makeProject();
  try {
    const barrelSource = 'export { shared } from "./source";\n';
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/source.ts", "export const shared = 1;\n");
    write(root, "src/barrel.ts", barrelSource);
    write(
      root,
      "src/consumer.ts",
      'import { shared } from "./source";\nexport const result = shared;\n',
    );
    const identity = symbolIdentity({
      source: barrelSource,
      marker: "shared",
      file: "src/barrel.ts",
      namespace: "value",
      declarationKind: "export",
      exportedName: "shared",
      localName: "shared",
    });

    const response = runSidecar(
      semanticRequest(root, [{ id: 62, operation: "symbol-use", symbol: identity }]),
    );

    assert.equal(response.results[0].assertion, "confirmed-no-static-references");
    assert.equal(response.results[0].total_evidence_count, 0);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 counts namespace property and element access through the exact source module", () => {
  for (const access of ["source.shared", 'source["shared"]']) {
    const root = makeProject();
    try {
      const source = "export const shared = 1;\n";
      write(
        root,
        "tsconfig.json",
        JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
      );
      write(root, "src/source.ts", source);
      write(
        root,
        "src/consumer.ts",
        `import * as source from "./source";\nexport const result = ${access};\n`,
      );
      const identity = symbolIdentity({
        source,
        marker: "shared",
        file: "src/source.ts",
        namespace: "value",
        declarationKind: "export",
        exportedName: "shared",
        localName: "shared",
      });

      const response = runSidecar(
        semanticRequest(root, [
          { id: 63, operation: "symbol-use", symbol: identity },
          { id: 64, operation: "symbol-trace", symbol: identity },
          { id: 65, operation: "symbol-impact", symbol: identity },
        ]),
      );

      assert.equal(response.results[0].assertion, "confirmed-used");
      assert.equal(response.results[0].total_evidence_count, 1);
      assert.equal(response.results[0].evidence[0].path, "src/consumer.ts");
      assert.equal(response.results[1].assertion, "references-found");
      assert.ok(response.results[1].evidence.some((entry) => entry.path === "src/consumer.ts"));
      assert.equal(response.results[2].assertion, "consumers-found");
      assert.deepEqual(response.results[2].data.direct_consumers, [
        { path: "src/consumer.ts", namespace: "value" },
      ]);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  }
});

test("protocol v7 tracks a named default export by its module export identity", () => {
  const root = makeProject();
  try {
    const source = "export default function execute(): string { return 'ok'; }\n";
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    write(root, "src/default.ts", source);
    write(root, "src/consumer.ts", 'import run from "./default";\nexport const result = run();\n');
    const identity = symbolIdentity({
      source,
      marker: "execute",
      file: "src/default.ts",
      namespace: "value",
      declarationKind: "export",
      exportedName: "default",
      localName: "default",
    });
    const response = runSidecar(
      semanticRequest(root, [{ id: 70, operation: "symbol-use", symbol: identity }]),
    );
    assert.equal(response.results[0].assertion, "confirmed-used");
    assert.equal(response.results[0].data.symbol.declaration_kind, "export");
    assert.equal(response.results[0].data.symbol.exported_name, "default");
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("protocol v7 preserves bulk symbol-use capacity and separately bounds graph queries", () => {
  const baseSymbol = {
    path: "src/value.ts",
    namespace: "value",
    declaration_kind: "export",
    exported_name: "value",
    local_name: "value",
    line: 1,
    col: 0,
  };
  const bulk = semanticRequest(
    sidecarRoot,
    Array.from({ length: 25_000 }, (_, id) => ({
      id,
      operation: "symbol-use",
      symbol: baseSymbol,
    })),
    { projects: [] },
  );
  assert.equal(parseRequest(bulk).queries.length, 25_000);
  assert.ok(Buffer.byteLength(JSON.stringify(bulk)) < 8 * 1024 * 1024);
  assert.throws(
    () =>
      parseRequest({
        ...bulk,
        queries: [...bulk.queries, { id: 25_000, operation: "symbol-use", symbol: baseSymbol }],
      }),
    /queries exceeds the 25000 item limit/,
  );
  assert.throws(
    () =>
      parseRequest(
        semanticRequest(
          sidecarRoot,
          Array.from({ length: 257 }, (_, id) => ({
            id,
            operation: "api-surface",
            entry_points: [],
          })),
          { projects: [] },
        ),
      ),
    /graph queries exceed the 256 item limit/,
  );
  const maximalBulkResponse = createSemanticResponse({
    selectedTsconfigs: ["tsconfig.json"],
    projectResults: [],
    results: bulk.queries.map((query) => ({
      queryId: query.id,
      operation: query.operation,
      assertion: "confirmed-used",
      status: "complete",
      evidence: [{ path: "src/consumer.ts", line: 1, col: 0, role: "value-reference" }],
      totalEvidenceCount: 1,
      data: { symbol: baseSymbol, selected_project: "tsconfig.json" },
    })),
    phaseTimings: { project_setup: 0, diagnostics: 0, semantic_queries: 0 },
    warnings: [],
    elapsedMs: 0,
  });
  assert.ok(Buffer.byteLength(JSON.stringify(maximalBulkResponse)) < 32 * 1024 * 1024);
});

test("rejects the removed protocol v2 without JSON stdout", () => {
  const result = spawnSync(executable, {
    cwd: sidecarRoot,
    input: JSON.stringify({
      protocol_version: 2,
      operation: "class-member-uses",
      root: sidecarRoot,
      projects: [],
      candidates: [],
    }),
    encoding: "utf8",
  });

  assert.equal(result.status, 2);
  assert.equal(result.stdout, "");
  assert.match(result.stderr, /unsupported protocol_version 2/);
});

test("rejects unknown arguments without JSON stdout", () => {
  for (const args of [["--session", "extra"], ["--status", "extra"], ["--bogus"]]) {
    const result = spawnSync(executable, args, { cwd: sidecarRoot, input: "", encoding: "utf8" });

    assert.equal(result.status, 2, args.join(" "));
    assert.equal(result.stdout, "", args.join(" "));
    assert.match(result.stderr, new RegExp(`unknown argument: ${args[0]}`), args.join(" "));
  }
});

test("rejects an unsupported operation in a batch request", () => {
  const result = spawnSync(executable, {
    cwd: sidecarRoot,
    input: JSON.stringify({
      ...semanticRequest(sidecarRoot, [], { projects: [] }),
      operation: "class-member-uses",
    }),
    encoding: "utf8",
  });

  assert.equal(result.status, 2);
  assert.equal(result.stdout, "");
  assert.match(result.stderr, /unsupported operation class-member-uses/);
});

test("rejects an unsupported operation in a session request", () => {
  const request = {
    ...semanticRequest(sidecarRoot, [], { projects: [] }),
    operation: "class-member-uses",
  };
  const result = spawnSync(executable, ["--session"], {
    cwd: sidecarRoot,
    input: `${JSON.stringify({ type: "analyze", request_id: 1, revision: 1, request })}\n`,
    encoding: "utf8",
  });

  assert.equal(result.status, 2);
  assert.equal(result.stdout, "");
  assert.match(result.stderr, /unsupported operation class-member-uses/);
});

test("rejects negative semantic query IDs", () => {
  const result = spawnSync(executable, {
    cwd: sidecarRoot,
    input: JSON.stringify(
      semanticRequest(
        sidecarRoot,
        [
          {
            id: -1,
            operation: "api-surface",
            entry_points: [],
            private_leak_candidates: [],
          },
        ],
        { projects: [] },
      ),
    ),
    encoding: "utf8",
  });

  assert.equal(result.status, 2);
  assert.equal(result.stdout, "");
  assert.match(result.stderr, /queries\[0\]\.id must be an integer/);
});

test("rejects unknown request fields and absolute symbol paths", () => {
  const unknown = spawnSync(executable, {
    cwd: sidecarRoot,
    input: JSON.stringify({
      ...semanticRequest(sidecarRoot, [], { projects: [] }),
      unexpected: true,
    }),
    encoding: "utf8",
  });
  assert.equal(unknown.status, 2);
  assert.match(unknown.stderr, /request contains unknown field unexpected/);

  const absolute = spawnSync(executable, {
    cwd: sidecarRoot,
    input: JSON.stringify(
      semanticRequest(
        sidecarRoot,
        [
          {
            id: 0,
            operation: "symbol-use",
            symbol: {
              path: path.join(sidecarRoot, "missing.ts"),
              namespace: "value",
              declaration_kind: "function",
              exported_name: "run",
              local_name: "run",
              line: 1,
              col: 0,
            },
            framework_contracts: [],
          },
        ],
        { projects: [] },
      ),
    ),
    encoding: "utf8",
  });
  assert.equal(absolute.status, 2);
  assert.match(absolute.stderr, /path must be project-relative/);
});

test("bounds and normalizes warning text", () => {
  const response = createSemanticResponse({
    selectedTsconfigs: ["\u{10000}.json", "\uE000.json"],
    projectResults: [],
    results: [],
    phaseTimings: { project_setup: 0, diagnostics: 0, semantic_queries: 0 },
    warnings: [`first\nwarning`, "first warning", "\u{10000}", "\uE000", "x".repeat(600)],
    elapsedMs: 1,
  });

  assert.deepEqual(response.selected_tsconfigs, ["\uE000.json", "\u{10000}.json"]);
  assert.equal(response.warnings.length, 4);
  assert.equal(response.warnings[0], "first warning");
  assert.equal(response.warnings[1].length, 512);
  assert.deepEqual(response.warnings.slice(2), ["\uE000", "\u{10000}"]);
});

test("rejects oversized stdin while reading", async () => {
  await assert.rejects(readAll(Readable.from(["12345"]), 4), /4 byte request limit/);
});

test("returns provenance for an empty semantic request", () => {
  const response = runSidecar(semanticRequest(sidecarRoot, [], { projects: [] }));

  assert.equal(response.protocol_version, WIRE_PROTOCOL_VERSION);
  assert.equal(response.operation, "semantic-queries");
  assert.equal(response.sidecar_version, sidecarVersion);
  assert.equal(response.backend, BACKEND.family);
  assert.deepEqual(response.selected_tsconfigs, []);
  assert.deepEqual(response.projects, []);
  assert.deepEqual(response.results, []);
});

test("persistent semantic session invalidates changed source without stale references", () => {
  const root = makeProject();
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    const repositorySource = ["export class UserRepository {", "  save(): void {}", "}", ""].join(
      "\n",
    );
    write(root, "src/repository.ts", repositorySource);
    write(
      root,
      "src/consumer.ts",
      'import { UserRepository } from "./repository"; new UserRepository().save();\n',
    );
    const save = symbolIdentity({
      source: repositorySource,
      marker: "save",
      file: "src/repository.ts",
      namespace: "value",
      declarationKind: "class_method",
      exportedName: "save",
      localName: "save",
      owner: "UserRepository",
    });
    const parsed = parseRequest(
      semanticRequest(root, [
        { id: 0, operation: "symbol-use", symbol: save, framework_contracts: [] },
      ]),
    );
    const snapshots = [];
    const session = createSemanticSession(root, {
      createApi: (cwd) => {
        const api = createApi({ cwd });
        return {
          updateSnapshot: (params) => {
            const snapshot = api.updateSnapshot(params);
            snapshots.push(snapshot);
            return snapshot;
          },
          close: () => api.close(),
        };
      },
    });
    try {
      const first = session.analyze(parsed, { revision: 1 });
      assert.equal(first.results[0].assertion, "confirmed-used");
      assert.equal(first.projectResults[0].program_reused_from_previous_snapshot, false);
      assert.equal(snapshots[0].isDisposed(), false);

      write(root, "src/consumer.ts", "export const unrelated = true;\n");
      const second = session.analyze(parsed, {
        revision: 2,
        fileChanges: { changed: [path.join(root, "src/consumer.ts")] },
      });
      assert.equal(second.results[0].assertion, "confirmed-no-static-references");
      assert.equal(second.projectResults[0].program_reused_from_previous_snapshot, true);
      assert.equal(second.projectResults[0].snapshot_revision, 2);
      assert.equal(second.projectResults[0].invalidation_kind, "incremental");
      assert.equal(snapshots[0].isDisposed(), true);
      assert.equal(snapshots[1].isDisposed(), false);

      const third = session.analyze(parsed, {
        revision: 3,
        fileChanges: { invalidateAll: true },
      });
      assert.equal(third.results[0].assertion, "confirmed-no-static-references");
      assert.equal(third.projectResults[0].program_reused_from_previous_snapshot, false);
      assert.equal(third.projectResults[0].snapshot_revision, 3);
      assert.equal(third.projectResults[0].invalidation_kind, "full");

      const addedConsumer = path.join(root, "src/new-consumer.ts");
      write(
        root,
        "src/new-consumer.ts",
        'import { UserRepository } from "./repository"; new UserRepository().save();\n',
      );
      const fourth = session.analyze(parsed, {
        revision: 4,
        fileChanges: { created: [addedConsumer] },
      });
      assert.equal(fourth.results[0].assertion, "confirmed-used");
      assert.equal(fourth.projectResults[0].invalidation_kind, "incremental");

      rmSync(addedConsumer);
      const fifth = session.analyze(parsed, {
        revision: 5,
        fileChanges: { deleted: [addedConsumer] },
      });
      assert.equal(fifth.results[0].assertion, "confirmed-no-static-references");
      assert.equal(fifth.projectResults[0].snapshot_revision, 5);
      session.close();
      assert.equal(
        snapshots.every((snapshot) => snapshot.isDisposed()),
        true,
      );
    } finally {
      session.close();
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("session mode frames revisions and reuses a compatible snapshot", () => {
  const root = makeProject();
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({ compilerOptions: { strict: true }, include: ["src/**/*.ts"] }),
    );
    const source = "export const value = 1;\n";
    write(root, "src/value.ts", source);
    const value = symbolIdentity({
      source,
      marker: "value",
      file: "src/value.ts",
      namespace: "value",
      declarationKind: "variable",
      exportedName: "value",
    });
    const body = semanticRequest(root, [
      { id: 0, operation: "symbol-use", symbol: value, framework_contracts: [] },
    ]);
    const input = [
      JSON.stringify({ type: "analyze", request_id: 11, revision: 1, request: body }),
      JSON.stringify({ type: "analyze", request_id: 12, revision: 2, request: body }),
      JSON.stringify({ type: "shutdown" }),
      "",
    ].join("\n");
    const result = spawnSync(executable, ["--session"], {
      cwd: sidecarRoot,
      input,
      encoding: "utf8",
    });
    assert.equal(result.status, 0, result.stderr);
    const responses = result.stdout
      .trim()
      .split("\n")
      .map((line) => JSON.parse(line));
    assert.deepEqual(
      responses.map((response) => [response.request_id, response.revision]),
      [
        [11, 1],
        [12, 2],
      ],
    );
    assert.equal(responses[1].response.projects[0].program_reused_from_previous_snapshot, true);
    assert.equal(responses[1].response.projects[0].invalidation_kind, "none");
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("framework contract requires the exact package declaration", () => {
  const root = makeProject();
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({
        compilerOptions: { strict: true, module: "nodenext", moduleResolution: "nodenext" },
        include: ["src/**/*.ts"],
      }),
    );
    write(
      root,
      "node_modules/lit/package.json",
      JSON.stringify({ name: "lit", version: "1.0.0", types: "index.d.ts" }),
    );
    write(
      root,
      "node_modules/lit/index.d.ts",
      "export declare class LitElement { protected render(): unknown; }\n",
    );
    const source = [
      'import { LitElement } from "lit";',
      "export class UserCard extends LitElement {",
      "  protected render(): unknown { return null; }",
      "}",
      "",
    ].join("\n");
    write(root, "src/card.ts", source);
    const render = symbolIdentity({
      source,
      marker: "render",
      file: "src/card.ts",
      namespace: "value",
      declarationKind: "class_method",
      exportedName: "render",
      localName: "render",
      owner: "UserCard",
    });
    const contract = {
      framework: "lit",
      package: "lit",
      heritage_symbol: "LitElement",
      heritage_names: ["LitElement"],
      relation: "extends",
      members: ["render"],
    };
    const response = analyzeSemanticQueries(
      parseRequest(
        semanticRequest(root, [
          {
            id: 0,
            operation: "symbol-use",
            symbol: render,
            framework_contracts: [contract],
          },
        ]),
      ),
    );
    assert.equal(
      response.results[0].assertion,
      "contract-preserved",
      JSON.stringify(response.results[0]),
    );
    assert.equal(response.results[0].data.framework_contract_relations.length, 1);
    assert.equal(response.results[0].data.framework_contract_relations[0].package, "lit");

    write(
      root,
      "src/local.ts",
      [
        "class LitElement { protected render(): unknown { return null; } }",
        "export class LocalCard extends LitElement {",
        "  protected render(): unknown { return null; }",
        "}",
        "",
      ].join("\n"),
    );
    const localSource = readFileSync(path.join(root, "src/local.ts"), "utf8");
    const localRender = symbolIdentity({
      source: localSource,
      marker: "render",
      file: "src/local.ts",
      namespace: "value",
      declarationKind: "class_method",
      exportedName: "render",
      localName: "render",
      owner: "LocalCard",
    });
    Object.assign(localRender, utf8Position(localSource, "render", 2));
    const localResponse = analyzeSemanticQueries(
      parseRequest(
        semanticRequest(root, [
          {
            id: 0,
            operation: "symbol-use",
            symbol: localRender,
            framework_contracts: [contract],
          },
        ]),
      ),
    );
    assert.deepEqual(localResponse.results[0].data.framework_contract_relations, []);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("framework contract relates a member only to the heritage types that declare it", () => {
  const root = makeProject();
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({
        compilerOptions: { strict: true, module: "nodenext", moduleResolution: "nodenext" },
        include: ["src/**/*.ts"],
      }),
    );
    write(
      root,
      "node_modules/@nestjs/common/package.json",
      JSON.stringify({ name: "@nestjs/common", version: "1.0.0", types: "index.d.ts" }),
    );
    write(
      root,
      "node_modules/@nestjs/common/index.d.ts",
      [
        "export interface OnModuleInit { onModuleInit(): any; }",
        "export interface OnModuleDestroy { onModuleDestroy(): any; }",
        "",
      ].join("\n"),
    );
    const source = [
      'import { OnModuleDestroy, OnModuleInit } from "@nestjs/common";',
      "export class Worker implements OnModuleInit, OnModuleDestroy {",
      "  onModuleInit(): void {}",
      "  onModuleDestroy(): void {}",
      "}",
      "",
    ].join("\n");
    write(root, "src/worker.ts", source);
    const lifecycleMembers = ["onModuleInit", "onModuleDestroy"];
    const contracts = ["OnModuleInit", "OnModuleDestroy"].map((heritageSymbol) => ({
      framework: "nestjs",
      package: "@nestjs/common",
      heritage_symbol: heritageSymbol,
      heritage_names: [heritageSymbol],
      relation: "implements",
      members: lifecycleMembers,
    }));
    for (const [memberName, heritageSymbol] of [
      ["onModuleInit", "OnModuleInit"],
      ["onModuleDestroy", "OnModuleDestroy"],
    ]) {
      const member = symbolIdentity({
        source,
        marker: memberName,
        file: "src/worker.ts",
        namespace: "value",
        declarationKind: "class_method",
        exportedName: memberName,
        localName: memberName,
        owner: "Worker",
      });
      const response = analyzeSemanticQueries(
        parseRequest(
          semanticRequest(root, [
            { id: 0, operation: "symbol-use", symbol: member, framework_contracts: contracts },
          ]),
        ),
      );
      const relations = response.results[0].data.framework_contract_relations;
      assert.equal(relations.length, 1, JSON.stringify(response.results[0]));
      assert.equal(relations[0].declaration.exported_name, heritageSymbol);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

const litContractQuery = (litDeclarations, classMembers, memberName) => {
  const root = makeProject();
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({
        compilerOptions: { strict: true, module: "nodenext", moduleResolution: "nodenext" },
        include: ["src/**/*.ts"],
      }),
    );
    write(
      root,
      "node_modules/lit/package.json",
      JSON.stringify({ name: "lit", version: "1.0.0", types: "index.d.ts" }),
    );
    write(root, "node_modules/lit/index.d.ts", [...litDeclarations, ""].join("\n"));
    const source = [
      'import { LitElement } from "lit";',
      "export class UserCard extends LitElement {",
      ...classMembers,
      "}",
      "",
    ].join("\n");
    write(root, "src/card.ts", source);
    const member = symbolIdentity({
      source,
      marker: memberName,
      file: "src/card.ts",
      namespace: "value",
      declarationKind: "class_method",
      exportedName: memberName,
      localName: memberName,
      owner: "UserCard",
    });
    const response = analyzeSemanticQueries(
      parseRequest(
        semanticRequest(root, [
          {
            id: 0,
            operation: "symbol-use",
            symbol: member,
            framework_contracts: [
              {
                framework: "lit",
                package: "lit",
                heritage_symbol: "LitElement",
                heritage_names: ["LitElement"],
                relation: "extends",
                members: ["render", "updated", "finalize"],
              },
            ],
          },
        ]),
      ),
    );
    return response.results[0];
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
};

const assertOneLitRelation = (result) => {
  assert.equal(result.assertion, "contract-preserved", JSON.stringify(result));
  assert.equal(result.data.framework_contract_relations.length, 1);
};

test("framework contract keeps a member that the heritage type inherits", () => {
  assertOneLitRelation(
    litContractQuery(
      [
        "export declare class ReactiveElement { protected updated(): void; }",
        "export declare class LitElement extends ReactiveElement { protected render(): unknown; }",
      ],
      ["  protected updated(): void {}"],
      "updated",
    ),
  );
});

test("framework contract keeps a static member of the heritage class", () => {
  assertOneLitRelation(
    litContractQuery(
      ["export declare class LitElement { static finalize(): void; }"],
      ["  static finalize(): void {}"],
      "finalize",
    ),
  );
});

test("framework contract keeps a member when a base type of the package does not resolve", () => {
  assertOneLitRelation(
    litContractQuery(
      [
        'import { ReactiveElement } from "@lit/missing";',
        "export declare class LitElement extends ReactiveElement {}",
      ],
      ["  protected updated(): void {}"],
      "updated",
    ),
  );
});

test("unknown external framework package provenance abstains", () => {
  const monorepo = makeProject();
  const root = path.join(monorepo, "packages", "app");
  // fallow names the work tree of the monorepo as the read scope root, so
  // the checker reads the root tsconfig and the framework package.
  const previousScopeRoot = process.env.FALLOW_TYPE_AWARE_SCOPE_ROOT;
  process.env.FALLOW_TYPE_AWARE_SCOPE_ROOT = monorepo;
  try {
    write(
      monorepo,
      "tsconfig.json",
      JSON.stringify({
        compilerOptions: { strict: true, module: "nodenext", moduleResolution: "nodenext" },
        include: ["packages/**/*.ts"],
      }),
    );
    write(monorepo, "packages/framework/lit.d.ts", "export declare class LitElement {}\n");
    const source = [
      'import { LitElement } from "../../framework/lit.js";',
      "export class UserCard extends LitElement {",
      "  protected render(): unknown { return null; }",
      "}",
      "",
    ].join("\n");
    write(root, "src/card.ts", source);
    const render = symbolIdentity({
      source,
      marker: "render",
      file: "src/card.ts",
      namespace: "value",
      declarationKind: "class_method",
      exportedName: "render",
      localName: "render",
      owner: "UserCard",
    });
    const response = analyzeSemanticQueries(
      parseRequest(
        semanticRequest(
          root,
          [
            {
              id: 0,
              operation: "symbol-use",
              symbol: render,
              framework_contracts: [
                {
                  framework: "lit",
                  package: "lit",
                  heritage_symbol: "LitElement",
                  heritage_names: ["LitElement"],
                  relation: "extends",
                  members: ["render"],
                },
              ],
            },
          ],
          { projects: ["../../tsconfig.json"] },
        ),
      ),
    );

    assert.equal(response.results[0].assertion, "no-confirmed-use");
    assert.equal(response.results[0].reasonCode, "framework-contract-provenance");
    assert.equal(response.results[0].data.closed_world_eligible, false);
  } finally {
    if (previousScopeRoot === undefined) delete process.env.FALLOW_TYPE_AWARE_SCOPE_ROOT;
    else process.env.FALLOW_TYPE_AWARE_SCOPE_ROOT = previousScopeRoot;
    rmSync(monorepo, { recursive: true, force: true });
  }
});

test("a query for a deleted file does not fail the other queries in the request", () => {
  const root = makeProject();
  try {
    write(root, "tsconfig.json", JSON.stringify({ include: ["src/**/*.ts"] }));
    write(root, "src/a.ts", "export const a = 1;\n");
    const symbol = (file) => ({
      path: file,
      namespace: "value",
      declaration_kind: "variable",
      exported_name: "a",
      local_name: "a",
      line: 1,
      col: 13,
    });
    const parsed = parseRequest(
      semanticRequest(root, [
        { id: 0, operation: "symbol-use", symbol: symbol("src/a.ts"), framework_contracts: [] },
        {
          id: 1,
          operation: "symbol-use",
          symbol: symbol("src/deleted.ts"),
          framework_contracts: [],
        },
      ]),
    );
    const { results } = analyzeSemanticQueries(parsed);
    assert.deepEqual(
      results.map((result) => result.assertion),
      ["confirmed-no-static-references", "no-confirmed-use"],
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("calls through an inherited optional contract credit implementing class members", () => {
  const root = makeProject();
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({
        compilerOptions: { strict: true, module: "esnext", moduleResolution: "bundler" },
        include: ["src/**/*.ts"],
      }),
    );
    write(
      root,
      "src/api.ts",
      [
        "export interface BasePipelineApi {",
        "  setWeatherState?(rain: number): void;",
        "  onWeatherChange?: (rain: number) => void;",
        "  resetWeather?(): void;",
        "  unusedHook?(): void;",
        "  unusedCallback?: () => void;",
        "}",
        "export interface SubPipelineApi extends BasePipelineApi {",
        "  render(): void;",
        "  resetWeather?(force?: boolean): void;",
        "}",
        "export function applyWeather(api: BasePipelineApi): void {",
        "  api.setWeatherState?.(1);",
        "  api.onWeatherChange?.(1);",
        "  api.resetWeather?.();",
        "}",
        "export const stubApi: BasePipelineApi = {",
        "  unusedHook() {},",
        "  unusedCallback: () => {},",
        "};",
        "const unusedCallback = (): void => {};",
        "export const shorthandStubApi: BasePipelineApi = { unusedCallback };",
        'export type UnusedCallbackType = BasePipelineApi["unusedCallback"];',
        "export class OtherPipeline implements BasePipelineApi {",
        "  unusedHook(): void {}",
        "  unusedCallback = (): void => {};",
        "}",
        "",
      ].join("\n"),
    );
    const implSource = [
      'import type { SubPipelineApi } from "./api";',
      "export class WebGlPipeline implements SubPipelineApi {",
      "  render(): void {}",
      "  setWeatherState(rain: number): void {",
      "    void rain;",
      "  }",
      "  onWeatherChange = (rain: number): void => {",
      "    void rain;",
      "  };",
      "  resetWeather(): void {}",
      "  unusedHook(): void {}",
      "  unusedCallback = (): void => {};",
      "}",
      "",
    ].join("\n");
    write(root, "src/impl.ts", implSource);

    const memberSymbol = (name, declarationKind) => {
      const symbol = symbolIdentity({
        source: implSource,
        marker: name,
        occurrence: 1,
        file: "src/impl.ts",
        namespace: "value",
        declarationKind,
        exportedName: name,
        owner: "WebGlPipeline",
      });
      Object.assign(symbol, utf8Position(implSource, name, 1));
      return symbol;
    };

    const response = runSidecar(
      semanticRequest(root, [
        {
          id: 1,
          operation: "symbol-use",
          symbol: memberSymbol("setWeatherState", "class_method"),
          framework_contracts: [],
        },
        {
          id: 2,
          operation: "symbol-use",
          symbol: memberSymbol("onWeatherChange", "class_property"),
          framework_contracts: [],
        },
        {
          id: 3,
          operation: "symbol-use",
          symbol: memberSymbol("resetWeather", "class_method"),
          framework_contracts: [],
        },
        {
          id: 4,
          operation: "symbol-use",
          symbol: memberSymbol("unusedHook", "class_method"),
          framework_contracts: [],
        },
        {
          id: 5,
          operation: "symbol-use",
          symbol: memberSymbol("unusedCallback", "class_property"),
          framework_contracts: [],
        },
      ]),
    );

    const byId = new Map(response.results.map((result) => [result.query_id, result]));
    for (const id of [1, 2, 3]) {
      const result = byId.get(id);
      assert.equal(result.assertion, "confirmed-used");
      assert.equal(result.status, "complete");
      assert.equal(result.reason_code, null);
      assert.deepEqual(result.omissions, []);
      assert.equal(result.total_evidence_count, 1);
      assert.equal(result.evidence[0].path, "src/api.ts");
      assert.equal(result.data.contract_relations[0].relation, "optional-contract");
    }
    for (const id of [4, 5]) {
      const result = byId.get(id);
      assert.equal(result.assertion, "no-confirmed-use");
      assert.equal(result.status, "partial");
      assert.equal(result.reason_code, "optional-contract");
      assert.equal(result.total_evidence_count, 0);
      assert.equal(result.data.closed_world_eligible, false);
      assert.equal(result.data.contract_relations[0].relation, "optional-contract");
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("optional contracts cover multiple and merged bases while guarding static, super, accessor direction, and typeof", () => {
  const root = makeProject();
  try {
    write(
      root,
      "tsconfig.json",
      JSON.stringify({
        compilerOptions: { strict: true, module: "esnext", moduleResolution: "bundler" },
        include: ["src/**/*.ts"],
      }),
    );
    const source = [
      "export interface Left { multi?(): void; merged?(): void }",
      "export interface Right { multi?(): void; merged?(): void }",
      "export interface Both extends Left, Right {}",
      "export interface MergedBoth extends Left {}",
      "export interface MergedBoth extends Right {}",
      "export class MultiImpl implements Both { multi(): void {} }",
      "export class MergedImpl implements MergedBoth { merged(): void {} }",
      "export function callRight(r: Right): void { r.multi?.(); r.merged?.(); }",
      "",
      "export interface StaticContract { tag: string; slot?(): void }",
      'export class StaticImpl implements StaticContract { tag = "ok"; static slot(): void {} }',
      "export function callSlot(x: StaticContract): void { x.slot?.(); }",
      "",
      "export class BaseOptional { hook?(): void {} }",
      "export class ChildOptional extends BaseOptional {",
      "  hook(): void {}",
      "  test(): void { super.hook?.(); }",
      "}",
      "",
      "export interface ReadWriteContract { readOnly?: number; writeOnly?: number }",
      "export class SetterOnlyImpl implements ReadWriteContract {",
      "  set readOnly(value: number) { void value; }",
      "  set writeOnly(value: number) { void value; }",
      "}",
      "export class GetterOnlyImpl implements ReadWriteContract {",
      "  get readOnly(): number { return 1; }",
      "  get writeOnly(): number { return 1; }",
      "}",
      "export function touchAccessors(api: ReadWriteContract): number {",
      "  api.writeOnly = 1;",
      "  return api.readOnly ?? 0;",
      "}",
      "",
      "export interface TypeQueryContract { onlyTypeQuery?(): void; directTypeQuery?(): void }",
      "export class TypeQueryImpl implements TypeQueryContract {",
      "  onlyTypeQuery(): void {}",
      "  directTypeQuery(): void {}",
      "}",
      "declare const contractApi: TypeQueryContract;",
      "declare const directImpl: TypeQueryImpl;",
      "export type ErasedContractQuery = typeof contractApi.onlyTypeQuery;",
      "export type DirectMemberQuery = typeof directImpl.directTypeQuery;",
      "",
    ].join("\n");
    write(root, "src/cases.ts", source);

    const memberSymbol = (owner, name, occurrence, declarationKind = "class_method") => {
      const symbol = symbolIdentity({
        source,
        marker: name,
        occurrence,
        file: "src/cases.ts",
        namespace: "value",
        declarationKind,
        exportedName: name,
        owner,
      });
      Object.assign(symbol, utf8Position(source, name, occurrence));
      return symbol;
    };

    const response = runSidecar(
      semanticRequest(root, [
        {
          id: 1,
          operation: "symbol-use",
          symbol: memberSymbol("MultiImpl", "multi", 3),
          framework_contracts: [],
        },
        {
          id: 2,
          operation: "symbol-use",
          symbol: memberSymbol("MergedImpl", "merged", 3),
          framework_contracts: [],
        },
        {
          id: 3,
          operation: "symbol-use",
          symbol: memberSymbol("StaticImpl", "slot", 2),
          framework_contracts: [],
        },
        {
          id: 4,
          operation: "symbol-use",
          symbol: memberSymbol("ChildOptional", "hook", 2),
          framework_contracts: [],
        },
        {
          id: 5,
          operation: "symbol-use",
          symbol: memberSymbol("BaseOptional", "hook", 1),
          framework_contracts: [],
        },
        {
          id: 6,
          operation: "symbol-use",
          symbol: memberSymbol("SetterOnlyImpl", "readOnly", 2),
          framework_contracts: [],
        },
        {
          id: 7,
          operation: "symbol-use",
          symbol: memberSymbol("SetterOnlyImpl", "writeOnly", 2),
          framework_contracts: [],
        },
        {
          id: 8,
          operation: "symbol-use",
          symbol: memberSymbol("GetterOnlyImpl", "readOnly", 3),
          framework_contracts: [],
        },
        {
          id: 9,
          operation: "symbol-use",
          symbol: memberSymbol("GetterOnlyImpl", "writeOnly", 3),
          framework_contracts: [],
        },
        {
          id: 10,
          operation: "symbol-use",
          symbol: memberSymbol("TypeQueryImpl", "onlyTypeQuery", 2),
          framework_contracts: [],
        },
        {
          id: 11,
          operation: "symbol-use",
          symbol: memberSymbol("TypeQueryImpl", "directTypeQuery", 2),
          framework_contracts: [],
        },
      ]),
    );

    const byId = new Map(response.results.map((result) => [result.query_id, result]));
    for (const id of [1, 2, 5, 7, 8, 11]) {
      const result = byId.get(id);
      assert.equal(result.assertion, "confirmed-used", `query ${id}`);
      assert.equal(result.status, "complete", `query ${id}`);
    }
    assert.equal(byId.get(3).assertion, "confirmed-no-static-references");
    assert.deepEqual(byId.get(3).data.contract_relations, []);
    for (const id of [4, 6, 9, 10]) {
      const result = byId.get(id);
      assert.equal(result.assertion, "no-confirmed-use", `query ${id}`);
      assert.equal(result.reason_code, "optional-contract", `query ${id}`);
      assert.equal(result.total_evidence_count, 0, `query ${id}`);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
