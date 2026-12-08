# Type-aware corpus summary

Gate: GO

- Candidates: 428
- Confirmation precision: 1
- Confirmed as used: 169 of 428 candidates (confirmation yield 0.39486)
- Checked confirmation yield (gate): 0.404306 over 418 checked candidates
- Contract-preserved false positives: 72
- Combined safe-resolution yield: 0.563084
- Independently adjudicated truth coverage: 0.567757
- Correct-unused retention: 1
- Abstention: 0.357477
- Candidates behind blocking diagnostics: 10 (share 0.023364)
- Candidates without type evidence (abstained or unresolved): 187 (share 0.436916)
- Median marginal CPU overhead: 585 ms
- P95 marginal CPU overhead (information, not a gate): 5287.5 ms
- P95 marginal wall overhead: 2550.088 ms
- Independent repositories with confirmed value: 7
- Semantic buckets with confirmed value: callback-inference, exact-cross-file-symbol-use, generics, plugin-api

No corpus-wide recall is claimed. Indeterminate candidates are excluded from adjudicated accuracy metrics.

Blocking diagnostics come from missing dependencies, which the corpus does not install, and from TypeScript 7 configuration incompatibility. Candidates in a program with blocking diagnostics have no type evidence and are excluded from the checked confirmation yield:

- astro: 5 blocked candidates; `packages/astro/tsconfig.test.json` (1 diagnostics), `packages/language-tools/language-server/tsconfig.build.json` (1 diagnostics)
- next.js: 4 blocked candidates; `tsconfig.json` (2 diagnostics)
- preact: 1 blocked candidates; `<inferred>` (1 diagnostics), `demo/tsconfig.json` (2 diagnostics)

Paths that both corpus runs ignore:

- zod: `deno/lib/**`. deno/lib is a copy of src that the build:deno script generates for deno.land/x. Its class members are public API there, but no package.json entry declares that.

Entry files that both corpus runs declare:

- typescript: `src/tsc/tsc.ts`, `src/typescript/typescript.ts`, `src/tsserver/server.ts`, `src/typingsInstaller/nodeTypingsInstaller.ts`, `src/watchGuard/watchGuard.ts`. Herebyfile.mjs bundles these files as the srcEntrypoint of each shipped program, and no Fallow plugin reads Herebyfile.mjs. The test harness entry is not declared, so the measured candidates are in the shipped compiler, services and server.

Raw machine output and source evidence remain under target/type-aware-corpus and are not tracked.
