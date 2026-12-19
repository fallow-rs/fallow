/**
 * A small workspace project that uses many of the inputs that a warm run can
 * cache: tsconfig `paths`, `extends` and `references`, plugin configs, scripts,
 * a CI workflow, a git hook, installed packages with binaries, and one finding
 * of most dead-code rules. A change of one input changes the report.
 */

const json = (value) => `${JSON.stringify(value, null, 2)}\n`;

const installed = (name, extra = {}) => [
  `node_modules/${name}/package.json`,
  json({ main: "index.js", name, version: "1.0.0", ...extra }),
];

export const MONOREPO_FILES = Object.fromEntries([
  [
    "package.json",
    json({
      devDependencies: {
        eslint: "^9.0.0",
        "eslint-config-local": "1.0.0",
        husky: "^9.0.0",
        "ci-pack": "1.0.0",
        "peer-host": "1.0.0",
        "tool-pack": "1.0.0",
        typescript: "^5.0.0",
        vitest: "^3.0.0",
      },
      name: "monorepo",
      private: true,
      scripts: {
        build: "tsc -b",
        generate: "node scripts/generate.mjs",
        lint: "eslint . --config eslint.config.mjs",
        test: "vitest --config vitest.config.ts",
        tool: "run-tool scripts/tool-input.ts",
      },
      workspaces: ["packages/*", "apps/*"],
    }),
  ],
  ["package-lock.json", json({ lockfileVersion: 3, name: "monorepo", packages: {} })],
  ["pnpm-workspace.yaml", "packages:\n  - packages/*\n  - apps/*\ncatalog:\n  left: ^1.0.0\n"],
  [".gitignore", "node_modules\ndist\n.fallow\n"],
  [
    ".github/workflows/ci.yml",
    "name: ci\non: push\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: npx ci-tool\n      - run: node scripts/ci-step.mjs\n",
  ],
  [".husky/pre-commit", "node scripts/hook.mjs\n"],
  [
    "tsconfig.base.json",
    json({
      compilerOptions: {
        baseUrl: ".",
        paths: { "@core/*": ["packages/core/src/*"], "@ui": ["packages/ui/src/index.ts"] },
      },
    }),
  ],
  [
    "tsconfig.json",
    json({
      extends: "./tsconfig.base.json",
      files: [],
      references: [{ path: "packages/core" }, { path: "apps/web" }],
    }),
  ],
  [
    "vitest.config.ts",
    'import { defineConfig } from "vitest/config";\nexport default defineConfig({\n  resolve: { alias: { "~helpers": "./test/helpers.ts" } },\n  test: { include: ["test/**/*.spec.ts"], setupFiles: ["./test/setup.ts"] },\n});\n',
  ],
  [
    "eslint.config.mjs",
    'import local from "eslint-config-local";\nimport rules from "./scripts/eslint-rules.mjs";\nexport default [local, rules];\n',
  ],
  ["scripts/eslint-rules.mjs", "export default {};\nexport const unusedRule = {};\n"],
  ["scripts/generate.mjs", 'import "./generate-part.mjs";\n'],
  ["scripts/generate-part.mjs", "export const part = 1;\n"],
  ["scripts/ci-step.mjs", "console.log('ci');\n"],
  ["scripts/hook.mjs", "console.log('hook');\n"],
  ["scripts/tool-input.ts", "export const input = 1;\n"],
  ["scripts/orphan.mjs", "export const orphan = 1;\n"],
  ["test/setup.ts", 'import "./helpers";\n'],
  ["test/other-setup.ts", "export const other = 1;\n"],
  ["test/helpers.ts", "export const helper = 1;\nexport const unusedHelper = 2;\n"],
  [
    "test/math.spec.ts",
    'import { test } from "vitest";\nimport { helper } from "~helpers";\nimport { add } from "@core/math";\ntest("add", () => { add(helper, 1); });\n',
  ],
  [
    "packages/core/package.json",
    json({
      dependencies: { "dep-used": "1.0.0", "dep-unused": "1.0.0" },
      exports: { ".": "./src/index.ts", "./math": "./src/math.ts" },
      name: "@repo/core",
      version: "1.0.0",
    }),
  ],
  ["packages/core/tsconfig.json", json({ extends: "../../tsconfig.base.json", include: ["src"] })],
  [
    "packages/core/src/index.ts",
    'import used from "dep-used";\nimport "dep-used/other";\nimport "dep-used/style.css?inline";\nexport * from "./math";\nexport { Kind } from "./kinds";\nconsole.log(used);\n',
  ],
  [
    "packages/core/src/math.ts",
    "export const add = (a: number, b: number) => a + b;\nexport const subtract = (a: number, b: number) => a - b;\n",
  ],
  [
    "packages/core/src/kinds.ts",
    "export enum Kind { First, Second, Third }\nexport class Box { open() {} close() {} }\n",
  ],
  ["packages/core/src/cycle-a.ts", 'import { b } from "./cycle-b";\nexport const a = () => b;\n'],
  ["packages/core/src/cycle-b.ts", 'import { a } from "./cycle-a";\nexport const b = () => a;\n'],
  [
    "packages/ui/package.json",
    json({
      devDependencies: { storybook: "^9.0.0", vite: "^7.0.0" },
      main: "./dist/index.js",
      name: "@repo/ui",
      peerDependencies: { react: "*" },
      scripts: { storybook: "storybook dev -p 6006" },
      version: "1.0.0",
    }),
  ],
  [
    "packages/ui/vite.config.ts",
    'import { defineConfig } from "vite";\nexport default defineConfig({ build: { lib: { entry: "src/index.ts" } } });\n',
  ],
  [
    "packages/ui/.storybook/main.ts",
    'export default { stories: ["../src/**/*.stories.tsx"], addons: ["@storybook/addon-docs"] };\n',
  ],
  ["packages/ui/src/index.ts", 'export { Button } from "./Button";\n'],
  [
    "packages/ui/src/Button.tsx",
    'import React from "react";\nimport "./button.css";\nexport const Button = () => <button className="primary" />;\nexport const ButtonProps = {};\n',
  ],
  ["packages/ui/src/button.css", ".primary { color: red; }\n.unused { color: blue; }\n"],
  [
    "packages/ui/src/Button.stories.tsx",
    'import { Button } from "./Button";\nexport default { component: Button };\nexport const Primary = {};\n',
  ],
  ["packages/ui/src/Orphan.tsx", "export const Orphan = () => null;\n"],
  [
    "apps/web/package.json",
    json({
      dependencies: { "@repo/core": "*", "@repo/ui": "*", next: "^15.0.0", react: "^19.0.0" },
      name: "web",
      private: true,
      scripts: { build: "next build", dev: "next dev" },
    }),
  ],
  [
    "apps/web/tsconfig.json",
    json({
      compilerOptions: { paths: { "@/*": ["./src/*"] } },
      exclude: ["dist"],
      extends: "../../tsconfig.base.json",
    }),
  ],
  ["apps/web/next.config.mjs", 'export default { transpilePackages: ["@repo/ui"] };\n'],
  [
    "apps/web/src/app/page.tsx",
    'import { Button } from "@repo/ui";\nimport { add } from "@repo/core/math";\nimport { label } from "@/lib/label";\nimport missing from "not-listed";\nexport default function Page() { return <Button key={add(1, 2)}>{label}{missing}</Button>; }\n',
  ],
  [
    "apps/web/src/app/layout.tsx",
    "export default function Layout({ children }) { return children; }\n",
  ],
  ["apps/web/src/lib/label.ts", 'export const label = "x";\nexport const unusedLabel = "y";\n'],
  [
    "apps/web/src/lib/orphan.ts",
    'import "./label";\nimport "lib/label";\nimport "../lib-wpa/label";\n',
  ],
  [
    "packages/core/spec/extra.tsx",
    'import { add } from "@core/math";\nexport const Extra = () => <p>{add(1, 2)}</p>;\n',
  ],
  installed("eslint", { bin: { eslint: "index.js" } }),
  installed("eslint-config-local", { peerDependencies: { eslint: "*", "peer-host": "*" } }),
  installed("peer-host"),
  installed("tool-pack", { bin: { "run-tool": "index.js" } }),
  installed("ci-pack", { bin: { "ci-tool": "index.js" } }),
  installed("dep-used", { exports: { ".": "./index.js" } }),
  installed("dep-unused"),
  installed("react"),
  installed("next", { bin: { next: "index.js" }, peerDependencies: { react: "*" } }),
  installed("vite", { bin: { vite: "index.js" } }),
  installed("vitest", { bin: { vitest: "index.js" } }),
  installed("typescript", { bin: { tsc: "index.js" } }),
  ["node_modules/dep-used/other.js", "module.exports = 1;\n"],
  ["node_modules/.package-lock.json", json({ packages: {} })],
]);
