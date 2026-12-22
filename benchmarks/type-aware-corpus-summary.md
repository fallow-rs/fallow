# Type-aware corpus summary

Gate: GO

- Candidates: 417
- Confirmation precision: 1
- Confirmed as used: 164 of 417 candidates (confirmation yield 0.393285)
- Checked confirmation yield (gate): 0.402948 over 407 checked candidates
- Contract-preserved false positives: 72
- Combined safe-resolution yield: 0.565947
- Independently adjudicated truth coverage: 0.570743
- Correct-unused retention: 1
- Abstention: 0.258993
- Candidates behind blocking diagnostics: 10 (share 0.023981)
- Candidates without type evidence (abstained or unresolved): 181 (share 0.434053)
- Median marginal CPU overhead: 3235 ms
- P95 marginal CPU overhead (information, not a gate): 10287.5 ms
- P95 marginal wall overhead: 12014.14 ms
- Independent repositories with confirmed value: 7
- Semantic buckets with confirmed value: callback-inference, exact-cross-file-symbol-use, generics, plugin-api

No corpus-wide recall is claimed. Indeterminate candidates are excluded from adjudicated accuracy metrics.

Blocking diagnostics come from missing dependencies, which the corpus does not install, and from TypeScript 7 configuration incompatibility. Candidates in a program with blocking diagnostics have no type evidence and are excluded from the checked confirmation yield:

- astro: 5 blocked candidates; `packages/astro/e2e/fixtures/actions-blog/tsconfig.json` (1 diagnostics), `packages/astro/e2e/fixtures/actions-react-19/tsconfig.json` (1 diagnostics), `packages/astro/e2e/fixtures/client-only/tsconfig.json` (1 diagnostics), `packages/astro/e2e/fixtures/cloudflare/tsconfig.json` (1 diagnostics), `packages/astro/test/fixtures/alias-tsconfig/tsconfig.json` (7 diagnostics), `packages/astro/test/fixtures/astro-env-content-collections/tsconfig.json` (1 diagnostics), `packages/astro/test/fixtures/content-collections-type-inference/tsconfig.json` (1 diagnostics), `packages/astro/test/fixtures/core-image-deletion/tsconfig.json` (2 diagnostics), `packages/astro/test/fixtures/core-image-ssg/tsconfig.json` (2 diagnostics), `packages/astro/test/fixtures/core-image-svg-in-island/tsconfig.json` (1 diagnostics), `packages/astro/test/fixtures/core-image-svg/tsconfig.json` (2 diagnostics), `packages/astro/test/fixtures/core-image/tsconfig.json` (2 diagnostics), `packages/astro/test/fixtures/css-deduplication/tsconfig.json` (1 diagnostics), `packages/astro/test/fixtures/custom-renderer/tsconfig.json` (2 diagnostics), `packages/astro/test/fixtures/live-loaders/tsconfig.json` (1 diagnostics), `packages/astro/test/fixtures/react-and-solid/tsconfig.json` (1 diagnostics), `packages/astro/test/fixtures/tsconfig-handling/tsconfig.json` (1 diagnostics), `packages/astro/tsconfig.test.json` (1 diagnostics), `packages/language-tools/astro-check/tsconfig.build.json` (1 diagnostics), `packages/language-tools/language-server/tsconfig.build.json` (1 diagnostics), `packages/language-tools/ts-plugin/tsconfig.build.json` (1 diagnostics), `packages/language-tools/vscode/tsconfig.build.json` (1 diagnostics), `packages/language-tools/yaml2ts/tsconfig.build.json` (1 diagnostics)
- next.js: 4 blocked candidates; `crates/next-core/js/tsconfig.json` (1 diagnostics), `test/lib/tsconfig.json` (2 diagnostics), `tsconfig.json` (2 diagnostics)
- preact: 1 blocked candidates; `<inferred>` (1 diagnostics), `demo/tsconfig.json` (2 diagnostics)

Paths that both corpus runs ignore:

- zod: `deno/lib/**`. deno/lib is a copy of src that the build:deno script generates for deno.land/x. Its class members are public API there, but no package.json entry declares that.

Entry files that both corpus runs declare:

- typescript: `src/tsc/tsc.ts`, `src/typescript/typescript.ts`, `src/tsserver/server.ts`, `src/typingsInstaller/nodeTypingsInstaller.ts`, `src/watchGuard/watchGuard.ts`. Herebyfile.mjs bundles these files as the srcEntrypoint of each shipped program, and no Fallow plugin reads Herebyfile.mjs. The test harness entry is not declared, so the measured candidates are in the shipped compiler, services and server.

Raw machine output and source evidence remain under target/type-aware-corpus and are not tracked.
