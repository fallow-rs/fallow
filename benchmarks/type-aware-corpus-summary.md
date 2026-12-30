# Type-aware corpus summary

Gate: GO

- Candidates: 342
- Confirmation precision: 1
- Confirmed as used: 137 of 342 candidates (confirmation yield 0.400585)
- Checked confirmation yield (gate): 0.413897 over 331 checked candidates
- Contract-preserved false positives: 25
- Combined safe-resolution yield: 0.473684
- Independently adjudicated truth coverage: 0.479532
- Correct-unused retention: 1
- Abstention: 0.309942
- Candidates behind blocking diagnostics: 11 (share 0.032164)
- Candidates without type evidence (abstained or unresolved): 180 (share 0.526316)
- Median marginal CPU overhead: 3080 ms
- P95 marginal CPU overhead (information, not a gate): 11177.5 ms
- P95 marginal wall overhead: 14504.257 ms
- Independent repositories with confirmed value: 7
- Semantic buckets with confirmed value: astro, callback-inference, exact-cross-file-symbol-use, framework-runtime, generics, plugin-api

No corpus-wide recall is claimed. Indeterminate candidates are excluded from adjudicated accuracy metrics.

Blocking diagnostics come from missing dependencies, which the corpus does not install, and from TypeScript 7 configuration incompatibility. Candidates in a program with blocking diagnostics have no type evidence and are excluded from the checked confirmation yield:

- astro: 1 blocked candidates; `packages/astro/e2e/fixtures/actions-blog/tsconfig.json` (1 diagnostics), `packages/astro/e2e/fixtures/actions-react-19/tsconfig.json` (1 diagnostics), `packages/astro/e2e/fixtures/client-only/tsconfig.json` (1 diagnostics), `packages/astro/e2e/fixtures/cloudflare/tsconfig.json` (1 diagnostics), `packages/astro/test/fixtures/alias-tsconfig/tsconfig.json` (7 diagnostics), `packages/astro/test/fixtures/astro-env-content-collections/tsconfig.json` (1 diagnostics), `packages/astro/test/fixtures/content-collections-type-inference/tsconfig.json` (1 diagnostics), `packages/astro/test/fixtures/core-image-deletion/tsconfig.json` (2 diagnostics), `packages/astro/test/fixtures/core-image-ssg/tsconfig.json` (2 diagnostics), `packages/astro/test/fixtures/core-image-svg-in-island/tsconfig.json` (1 diagnostics), `packages/astro/test/fixtures/core-image-svg/tsconfig.json` (2 diagnostics), `packages/astro/test/fixtures/core-image/tsconfig.json` (2 diagnostics), `packages/astro/test/fixtures/css-deduplication/tsconfig.json` (1 diagnostics), `packages/astro/test/fixtures/custom-renderer/tsconfig.json` (2 diagnostics), `packages/astro/test/fixtures/live-loaders/tsconfig.json` (1 diagnostics), `packages/astro/test/fixtures/react-and-solid/tsconfig.json` (1 diagnostics), `packages/astro/test/fixtures/tsconfig-handling/tsconfig.json` (1 diagnostics), `packages/astro/tsconfig.test.json` (1 diagnostics), `packages/language-tools/astro-check/tsconfig.build.json` (1 diagnostics), `packages/language-tools/language-server/tsconfig.build.json` (1 diagnostics), `packages/language-tools/ts-plugin/tsconfig.build.json` (1 diagnostics), `packages/language-tools/vscode/tsconfig.build.json` (1 diagnostics), `packages/language-tools/yaml2ts/tsconfig.build.json` (1 diagnostics)
- next.js: 4 blocked candidates; `crates/next-core/js/tsconfig.json` (1 diagnostics), `test/lib/tsconfig.json` (2 diagnostics), `tsconfig.json` (2 diagnostics)
- preact: 1 blocked candidates; `<inferred>` (1 diagnostics), `demo/tsconfig.json` (2 diagnostics)
- query: 5 blocked candidates; `examples/angular/auto-refetching/tsconfig.json` (1 diagnostics), `examples/angular/basic-persister/tsconfig.json` (1 diagnostics), `examples/angular/basic/tsconfig.json` (1 diagnostics), `examples/angular/devtools-panel/tsconfig.json` (1 diagnostics), `examples/angular/infinite-query-with-max-pages/tsconfig.json` (1 diagnostics), `examples/angular/optimistic-updates/tsconfig.json` (1 diagnostics), `examples/angular/pagination/tsconfig.json` (1 diagnostics), `examples/angular/query-options-from-a-service/tsconfig.json` (1 diagnostics), `examples/angular/router/tsconfig.json` (1 diagnostics), `examples/angular/rxjs/tsconfig.json` (1 diagnostics), `examples/angular/simple/tsconfig.json` (1 diagnostics), `examples/react/nextjs-app-prefetching/tsconfig.json` (1 diagnostics), `examples/react/nextjs-suspense-streaming/tsconfig.json` (1 diagnostics), `examples/react/optimistic-updates-cache/tsconfig.json` (1 diagnostics), `examples/react/optimistic-updates-ui/tsconfig.json` (1 diagnostics), `examples/react/react-native/tsconfig.json` (1 diagnostics), `examples/solid/astro/tsconfig.json` (1 diagnostics), `examples/solid/solid-start-streaming/tsconfig.json` (2 diagnostics), `examples/svelte/auto-refetching/tsconfig.json` (2 diagnostics), `examples/svelte/basic/tsconfig.json` (2 diagnostics), `examples/svelte/load-more-infinite-scroll/tsconfig.json` (2 diagnostics), `examples/svelte/optimistic-updates/tsconfig.json` (2 diagnostics), `examples/svelte/playground/tsconfig.json` (2 diagnostics), `examples/svelte/simple/tsconfig.json` (1 diagnostics), `examples/svelte/ssr/tsconfig.json` (2 diagnostics), `examples/svelte/star-wars/tsconfig.json` (4 diagnostics), `examples/vue/dependent-queries/tsconfig.json` (1 diagnostics), `examples/vue/simple/tsconfig.json` (1 diagnostics), `integrations/angular-cli-20/tsconfig.app.json` (1 diagnostics), `integrations/react-next-14/tsconfig.json` (1 diagnostics), `integrations/react-next-15/tsconfig.json` (1 diagnostics)

Paths that both corpus runs ignore:

- zod: `deno/lib/**`. deno/lib is a copy of src that the build:deno script generates for deno.land/x. Its class members are public API there, but no package.json entry declares that.

Entry files that both corpus runs declare:

- typescript: `src/tsc/tsc.ts`, `src/typescript/typescript.ts`, `src/tsserver/server.ts`, `src/typingsInstaller/nodeTypingsInstaller.ts`, `src/watchGuard/watchGuard.ts`. Herebyfile.mjs bundles these files as the srcEntrypoint of each shipped program, and no Fallow plugin reads Herebyfile.mjs. The test harness entry is not declared, so the measured candidates are in the shipped compiler, services and server.

Raw machine output and source evidence remain under target/type-aware-corpus and are not tracked.
